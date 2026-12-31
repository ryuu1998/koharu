use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, bail, ensure};
use image::ImageFormat;
use parking_lot::Mutex;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{State, Window};
use tauri_runtime_cef::CefRuntime;
use uuid::Uuid;

use super::{Bytes, Error};

const MAX_CATALOG_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PAGE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PAGE_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 50_000;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ReaderLayout {
    #[default]
    Single,
    Spread,
    Webtoon,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ReaderDirection {
    #[default]
    Rtl,
    Ltr,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ReaderFit {
    #[default]
    Page,
    Width,
    Height,
    Original,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
pub struct ReaderSettings {
    pub layout: ReaderLayout,
    pub direction: ReaderDirection,
    pub fit: ReaderFit,
    pub zoom: f64,
}

impl Default for ReaderSettings {
    fn default() -> Self {
        Self {
            layout: ReaderLayout::Single,
            direction: ReaderDirection::Rtl,
            fit: ReaderFit::Page,
            zoom: 1.0,
        }
    }
}

impl ReaderSettings {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.zoom.is_finite() && (0.1..=8.0).contains(&self.zoom),
            "reader zoom must be between 10% and 800%"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
pub struct ReaderProgress {
    #[specta(type = f64)]
    pub page: usize,
    pub offset: f64,
    pub finished: bool,
}

#[derive(Clone, Debug, Serialize, Type)]
pub struct ReaderBook {
    pub id: String,
    pub path: String,
    pub name: String,
    pub folder: String,
    #[specta(type = f64)]
    pub pages: usize,
    #[specta(type = f64)]
    pub size: u64,
    pub added_at: f64,
    /// Names the cover `get_reader_cover` answers, anew when the file changes.
    pub cover: Option<String>,
    pub error: Option<String>,
    pub progress: Option<ReaderProgress>,
}

#[derive(Clone, Debug, Serialize, Type)]
pub struct ReaderFolderError {
    pub path: String,
    pub error: String,
}

#[derive(Clone, Debug, Serialize, Type)]
pub struct ReaderLibrary {
    pub folders: Vec<String>,
    pub books: Vec<ReaderBook>,
    pub settings: ReaderSettings,
    pub folder_errors: Vec<ReaderFolderError>,
}

#[derive(Clone, Debug, Serialize, Type)]
pub struct ReaderPageInfo {
    pub name: String,
    pub mime: String,
}

#[derive(Clone, Debug, Serialize, Type)]
pub struct ReaderSession {
    pub id: String,
    pub name: String,
    pub pages: Vec<ReaderPageInfo>,
    #[specta(type = f64)]
    pub page: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct FileVersion {
    size: u64,
    modified: Option<(u64, u32)>,
}

impl FileVersion {
    fn of(file: &File) -> Result<Self> {
        let metadata = file.metadata()?;
        ensure!(metadata.is_file(), "reader archive is not a file");
        Ok(Self {
            size: metadata.len(),
            modified: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|time| (time.as_secs(), time.subsec_nanos())),
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct CatalogBook {
    id: String,
    path: PathBuf,
    name: String,
    folder: PathBuf,
    pages: usize,
    size: u64,
    added_at: f64,
    version: Option<FileVersion>,
    progress: Option<ReaderProgress>,
}

/// What the largest card shows sharply. A cover's name carries it, so covers kept at another size
/// are made again.
const COVER_SIZE: (u32, u32) = (576, 768);

impl CatalogBook {
    fn cover(&self) -> Option<String> {
        let version = self.version.as_ref()?;
        let (seconds, nanos) = version.modified.unwrap_or_default();
        Some(format!(
            "{}-{}-{seconds}-{nanos}-{}.webp",
            self.id, version.size, COVER_SIZE.1
        ))
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Catalog {
    folders: Vec<PathBuf>,
    books: Vec<CatalogBook>,
    settings: ReaderSettings,
}

#[derive(Clone)]
struct PageEntry {
    index: usize,
    name: String,
    mime: &'static str,
    size: u64,
    crc: u32,
}

struct OpenBook {
    id: String,
    path: PathBuf,
    version: FileVersion,
    pages: Vec<PageEntry>,
    cancelled: AtomicBool,
}

impl OpenBook {
    fn read(&self, page: usize) -> Result<Vec<u8>> {
        ensure!(
            !self.cancelled.load(Ordering::Acquire),
            "reader session is closed"
        );
        let entry = self
            .pages
            .get(page)
            .context("page is outside this chapter")?;
        let file = File::open(&self.path).context("could not open the chapter file")?;
        ensure!(
            FileVersion::of(&file)? == self.version,
            "chapter changed on disk; reopen it to load the updated archive"
        );
        let mut archive = zip::ZipArchive::new(file)?;
        let bytes = read_entry(&mut archive, entry)?;
        let file = archive.into_inner();
        ensure!(
            FileVersion::of(&file)? == self.version
                && FileVersion::of(&File::open(&self.path)?)? == self.version,
            "chapter changed while reading; reopen it to load the updated archive"
        );
        ensure!(
            !self.cancelled.load(Ordering::Acquire),
            "reader session is closed"
        );
        Ok(bytes)
    }
}

struct LibraryState {
    path: PathBuf,
    load_error: Option<String>,
    catalog: Catalog,
    errors: BTreeMap<String, String>,
    folder_errors: Vec<ReaderFolderError>,
    session: Option<Arc<OpenBook>>,
}

#[derive(Clone)]
pub(crate) struct ReaderState {
    inner: Arc<Mutex<LibraryState>>,
    /// Held through a scan, which leaves `inner` free so reading goes on.
    scan: Arc<Mutex<()>>,
    reads: Arc<tokio::sync::Semaphore>,
    covers: Arc<tokio::sync::Semaphore>,
}

impl ReaderState {
    pub(crate) fn new() -> Result<Self> {
        let path = dirs::data_local_dir()
            .context("could not locate the local application data directory")?
            .join("koharu")
            .join("reader-library.json");
        match Self::at(path.clone()) {
            Ok(state) => Ok(state),
            Err(error) => Ok(Self::with(
                path,
                Catalog::default(),
                Some(format!(
                    "Saved reader library could not be opened: {error:#}. The file was preserved."
                )),
            )),
        }
    }

    fn with(path: PathBuf, catalog: Catalog, load_error: Option<String>) -> Self {
        let cores = std::thread::available_parallelism().map_or(4, usize::from);
        Self {
            scan: Arc::default(),
            reads: Arc::new(tokio::sync::Semaphore::new(2)),
            covers: Arc::new(tokio::sync::Semaphore::new(cores)),
            inner: Arc::new(Mutex::new(LibraryState {
                path,
                load_error,
                catalog,
                errors: BTreeMap::new(),
                folder_errors: Vec::new(),
                session: None,
            })),
        }
    }

    fn at(path: PathBuf) -> Result<Self> {
        let catalog = match File::open(&path) {
            Ok(file) => {
                ensure!(
                    file.metadata()?.len() <= MAX_CATALOG_BYTES,
                    "reader library is too large"
                );
                let catalog: Catalog = serde_json::from_reader(file)
                    .context("could not read the saved reader library")?;
                catalog.settings.validate()?;
                catalog
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Catalog::default(),
            Err(error) => return Err(error.into()),
        };
        Ok(Self::with(path, catalog, None))
    }

    /// Scans the folders for new, changed, and missing chapters.
    fn refresh(&self, folder: Option<PathBuf>) -> Result<ReaderLibrary> {
        let _scan = self.scan.lock();
        let known = {
            let state = self.inner.lock();
            state.loaded()?;
            state.catalog.clone()
        };
        let mut folders = known.folders;
        if let Some(folder) = folder {
            let folder =
                fs::canonicalize(folder).context("could not access the selected folder")?;
            ensure!(folder.is_dir(), "select a folder containing CBZ chapters");
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        }
        let mut folder_errors = Vec::new();
        let mut found = Vec::new();
        for folder in &folders {
            let entries = match fs::read_dir(folder) {
                Ok(entries) => entries,
                Err(error) => {
                    folder_errors.push(ReaderFolderError {
                        path: display_path(folder),
                        error: format!("Folder unavailable: {error}"),
                    });
                    continue;
                }
            };
            for entry in entries {
                match entry {
                    // The folder is canonical, so its files' paths are too.
                    Ok(entry) => {
                        let path = entry.path();
                        if entry.file_type().is_ok_and(|kind| kind.is_file())
                            && path
                                .extension()
                                .is_some_and(|extension| extension.eq_ignore_ascii_case("cbz"))
                        {
                            found.push((folder, path));
                        }
                    }
                    Err(error) => folder_errors.push(ReaderFolderError {
                        path: display_path(folder),
                        error: format!("Could not scan a folder entry: {error}"),
                    }),
                }
            }
        }
        alphanumeric_sort::sort_slice_by_path_key(&mut found, |(_, path)| path.as_path());
        let books: HashMap<&Path, &CatalogBook> = known
            .books
            .iter()
            .map(|book| (book.path.as_path(), book))
            .collect();
        let scanned: Vec<Result<(FileVersion, usize)>> = found
            .par_iter()
            .map(|(_, path)| {
                let file = File::open(path)?;
                let version = FileVersion::of(&file)?;
                if let Some(book) = books.get(path.as_path())
                    && book.version.as_ref() == Some(&version)
                {
                    return Ok((version, book.pages));
                }
                let pages = index_pages(&mut zip::ZipArchive::new(file)?)?;
                Ok((version, pages.len()))
            })
            .collect();

        let mut state = self.inner.lock();
        // Read again: progress and settings may have been saved meanwhile.
        let mut catalog = state.catalog.clone();
        let mut places: HashMap<PathBuf, usize> = catalog
            .books
            .iter()
            .enumerate()
            .map(|(index, book)| (book.path.clone(), index))
            .collect();
        let mut errors = BTreeMap::new();
        let mut present = HashSet::new();
        for ((folder, path), result) in found.iter().zip(scanned) {
            let index = *places.entry(path.clone()).or_insert_with(|| {
                catalog.books.push(CatalogBook {
                    id: Uuid::new_v4().to_string(),
                    path: path.clone(),
                    name: path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    folder: folder.to_path_buf(),
                    pages: 0,
                    size: 0,
                    added_at: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs_f64()
                        * 1000.0,
                    version: None,
                    progress: None,
                });
                catalog.books.len() - 1
            });
            let book = &mut catalog.books[index];
            present.insert(book.id.clone());
            match result {
                Ok((version, pages)) => {
                    book.size = version.size;
                    book.pages = pages;
                    book.version = Some(version);
                    if let Some(progress) = &mut book.progress {
                        progress.page = progress.page.min(pages - 1);
                    }
                }
                Err(error) => {
                    errors.insert(book.id.clone(), format!("{error:#}"));
                }
            }
        }
        for book in &catalog.books {
            if !present.contains(&book.id) {
                errors.insert(
                    book.id.clone(),
                    "Chapter unavailable. Reconnect its folder or restore the file, then refresh."
                        .to_owned(),
                );
            }
        }
        catalog.folders = folders;
        state.persist(&catalog)?;
        state.catalog = catalog;
        state.errors = errors;
        state.folder_errors = folder_errors;
        state.prune_covers();
        Ok(state.library())
    }

    /// Takes a folder out of the library. Its files stay on disk, and its
    /// chapters' progress in the catalog, for when it's added again.
    fn remove(&self, folder: &str) -> Result<ReaderLibrary> {
        // A scan under way would put the folder back.
        let _scan = self.scan.lock();
        let mut state = self.inner.lock();
        let mut catalog = state.catalog.clone();
        catalog.folders.retain(|path| display_path(path) != folder);
        state.persist(&catalog)?;
        state.catalog = catalog;
        state.folder_errors.retain(|failure| failure.path != folder);
        Ok(state.library())
    }

    /// A chapter's cover as WebP, kept on disk until its file changes.
    fn cover(&self, book: &str) -> Result<Vec<u8>> {
        let (path, version, cover) = {
            let state = self.inner.lock();
            let book = state
                .catalog
                .books
                .iter()
                .find(|entry| entry.id == book)
                .context("chapter is not registered in the library")?;
            let name = book.cover().context("chapter has not been scanned")?;
            (
                book.path.clone(),
                book.version.clone(),
                state.covers().join(name),
            )
        };
        if let Ok(bytes) = fs::read(&cover) {
            return Ok(bytes);
        }
        let file = File::open(&path)?;
        ensure!(
            Some(FileVersion::of(&file)?) == version,
            "chapter changed on disk; refresh the library"
        );
        let mut archive = zip::ZipArchive::new(file)?;
        let pages = index_pages(&mut archive)?;
        let image = decode_cover(read_entry(&mut archive, &pages[0])?)?
            .thumbnail(COVER_SIZE.0, COVER_SIZE.1)
            .to_rgba8();
        let bytes = webp::Encoder::from_rgba(image.as_raw(), image.width(), image.height())
            .encode(82.0)
            .to_vec();
        if let Err(error) = keep_cover(&cover, &bytes) {
            tracing::warn!("a cover couldn't be kept: {error:#}");
        }
        Ok(bytes)
    }
}

fn keep_cover(path: &Path, bytes: &[u8]) -> Result<()> {
    let folder = path.parent().context("a cover has no folder")?;
    fs::create_dir_all(folder)?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    temporary.write_all(bytes)?;
    temporary.persist(path)?;
    Ok(())
}

impl LibraryState {
    /// Fails when the saved library couldn't be read, so nothing replaces it.
    fn loaded(&self) -> Result<()> {
        if let Some(error) = &self.load_error {
            bail!("{error}");
        }
        Ok(())
    }

    fn covers(&self) -> PathBuf {
        self.path.with_file_name("reader-covers")
    }

    /// Removes the covers of files that changed.
    fn prune_covers(&self) {
        let current: HashSet<_> = self
            .catalog
            .books
            .iter()
            .filter_map(CatalogBook::cover)
            .collect();
        for entry in fs::read_dir(self.covers()).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".webp") && !current.contains(name.as_ref()) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    fn persist(&self, catalog: &Catalog) -> Result<()> {
        self.loaded()?;
        let parent = self
            .path
            .parent()
            .context("reader library has no parent folder")?;
        fs::create_dir_all(parent)?;
        let bytes = serde_json::to_vec(catalog)?;
        ensure!(
            bytes.len() as u64 <= MAX_CATALOG_BYTES,
            "reader library is too large"
        );
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        temporary.write_all(&bytes)?;
        temporary.as_file().sync_all()?;
        temporary.persist(&self.path).map_err(|error| error.error)?;
        Ok(())
    }

    fn library(&self) -> ReaderLibrary {
        ReaderLibrary {
            folders: self
                .catalog
                .folders
                .iter()
                .map(|path| display_path(path))
                .collect(),
            settings: self.catalog.settings.clone(),
            folder_errors: self.folder_errors.clone(),
            books: self
                .catalog
                .books
                .iter()
                // A removed folder's chapters stay only for their progress.
                .filter(|book| self.catalog.folders.contains(&book.folder))
                .map(|book| ReaderBook {
                    id: book.id.clone(),
                    path: display_path(&book.path),
                    name: book.name.clone(),
                    folder: display_path(&book.folder),
                    pages: book.pages,
                    size: book.size,
                    added_at: book.added_at,
                    cover: book.cover(),
                    error: self.errors.get(&book.id).cloned(),
                    progress: book.progress.clone(),
                })
                .collect(),
        }
    }

    fn open(&mut self, book: &str) -> Result<ReaderSession> {
        let book = self
            .catalog
            .books
            .iter()
            .find(|entry| entry.id == book)
            .context("chapter is not registered in the library")?;
        let file = File::open(&book.path)
            .context("chapter is unavailable; reconnect its folder and refresh")?;
        let version = FileVersion::of(&file)?;
        let mut archive = zip::ZipArchive::new(file).context("could not open this CBZ chapter")?;
        let pages = index_pages(&mut archive)?;
        let id = Uuid::new_v4().to_string();
        let session = ReaderSession {
            id: id.clone(),
            name: book.name.clone(),
            page: book
                .progress
                .as_ref()
                .map_or(0, |progress| progress.page.min(pages.len() - 1)),
            pages: pages
                .iter()
                .map(|page| ReaderPageInfo {
                    name: page.name.clone(),
                    mime: page.mime.to_owned(),
                })
                .collect(),
        };
        let opened = Arc::new(OpenBook {
            id,
            path: book.path.clone(),
            version,
            pages,
            cancelled: AtomicBool::new(false),
        });
        if book.version.as_ref() != Some(&opened.version) || book.pages != opened.pages.len() {
            let mut catalog = self.catalog.clone();
            let updated = catalog
                .books
                .iter_mut()
                .find(|entry| entry.id == book.id)
                .context("chapter is no longer registered")?;
            updated.pages = opened.pages.len();
            updated.size = opened.version.size;
            updated.version = Some(opened.version.clone());
            if let Some(progress) = &mut updated.progress {
                progress.page = progress.page.min(updated.pages - 1);
            }
            self.persist(&catalog)?;
            self.catalog = catalog;
        }
        if let Some(previous) = self.session.replace(opened) {
            previous.cancelled.store(true, Ordering::Release);
        }
        Ok(session)
    }
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn page_mime(name: &str) -> Option<&'static str> {
    let path = Path::new(name);
    if path
        .components()
        .any(|part| part.as_os_str().eq_ignore_ascii_case("__MACOSX"))
        || path.file_name()?.to_str()?.starts_with("._")
    {
        return None;
    }
    let extension = path.extension()?.to_str()?;
    if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        Some("image/jpeg")
    } else if extension.eq_ignore_ascii_case("png") {
        Some("image/png")
    } else if extension.eq_ignore_ascii_case("webp") {
        Some("image/webp")
    } else {
        None
    }
}

fn index_pages(archive: &mut zip::ZipArchive<File>) -> Result<Vec<PageEntry>> {
    ensure!(
        archive.len() <= MAX_ARCHIVE_ENTRIES,
        "archive contains too many entries"
    );
    let mut pages = Vec::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        if !entry.is_file() {
            continue;
        }
        let name = entry.name()?.into_owned();
        let Some(mime) = page_mime(&name) else {
            continue;
        };
        ensure!(
            entry.size() <= MAX_PAGE_BYTES && entry.compressed_size() <= MAX_PAGE_BYTES,
            "page {} exceeds the 64 MiB reader limit",
            name
        );
        pages.push(PageEntry {
            index,
            name,
            mime,
            size: entry.size(),
            crc: entry.crc32(),
        });
    }
    alphanumeric_sort::sort_slice_by_str_key(&mut pages, |page| &page.name);
    ensure!(
        !pages.is_empty(),
        "CBZ contains no supported JPEG, PNG, or WebP pages"
    );
    Ok(pages)
}

fn read_entry(archive: &mut zip::ZipArchive<File>, expected: &PageEntry) -> Result<Vec<u8>> {
    let mut entry = archive.by_index(expected.index)?;
    ensure!(
        entry.name()?.as_ref() == expected.name
            && entry.size() == expected.size
            && entry.crc32() == expected.crc,
        "chapter contents changed; reopen it to load the updated archive"
    );
    let mut bytes = Vec::new();
    entry
        .by_ref()
        .take(MAX_PAGE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_PAGE_BYTES,
        "page exceeds the 64 MiB reader limit"
    );
    validate_image(&bytes)?;
    Ok(bytes)
}

/// Goes by the bytes: archives often hold JPEGs named `.png`, and the web view
/// reads an image by its bytes too.
fn validate_image(bytes: &[u8]) -> Result<()> {
    let format =
        image::guess_format(bytes).context("page image format is unsupported or corrupt")?;
    ensure!(
        matches!(
            format,
            ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
        ),
        "page image format is unsupported"
    );
    let (width, height) =
        image::ImageReader::with_format(Cursor::new(bytes), format).into_dimensions()?;
    ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_PAGE_PIXELS,
        "page exceeds the 64 megapixel reader limit"
    );
    Ok(())
}

fn decode_cover(bytes: Vec<u8>) -> Result<image::DynamicImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_PAGE_PIXELS * 4);
    reader.limits(limits);
    Ok(reader.decode()?)
}

async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T> + Send + 'static,
) -> std::result::Result<T, Error> {
    Ok(tokio::task::spawn_blocking(operation)
        .await
        .context("reader operation stopped unexpectedly")??)
}

/// The library as last saved; `refresh_reader_library` scans its folders.
#[tauri::command]
#[specta::specta]
pub(crate) async fn get_reader_library(
    state: State<'_, ReaderState>,
) -> std::result::Result<ReaderLibrary, Error> {
    let state = state.inner.clone();
    blocking(move || {
        let state = state.lock();
        state.loaded()?;
        Ok(state.library())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn browse_reader_folder(
    window: Window<CefRuntime>,
    state: State<'_, ReaderState>,
) -> std::result::Result<Option<ReaderLibrary>, Error> {
    let Some(folder) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .pick_folder()
        .await
    else {
        return Ok(None);
    };
    let path = folder.path().to_owned();
    let state = state.inner().clone();
    blocking(move || state.refresh(Some(path)).map(Some)).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn remove_reader_folder(
    folder: String,
    state: State<'_, ReaderState>,
) -> std::result::Result<ReaderLibrary, Error> {
    let state = state.inner().clone();
    blocking(move || state.remove(&folder)).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn refresh_reader_library(
    state: State<'_, ReaderState>,
) -> std::result::Result<ReaderLibrary, Error> {
    let state = state.inner().clone();
    blocking(move || state.refresh(None)).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_reader_cover(
    book: String,
    state: State<'_, ReaderState>,
) -> std::result::Result<Bytes, Error> {
    let state = state.inner().clone();
    let permit = state
        .covers
        .clone()
        .acquire_owned()
        .await
        .context("reader cover loading has stopped")?;
    blocking(move || {
        let _permit = permit;
        state.cover(&book).map(Bytes)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn open_reader_book(
    book: String,
    state: State<'_, ReaderState>,
) -> std::result::Result<ReaderSession, Error> {
    let state = state.inner.clone();
    blocking(move || state.lock().open(&book)).await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn get_reader_page(
    session: String,
    page: u32,
    state: State<'_, ReaderState>,
) -> std::result::Result<Bytes, Error> {
    let permit = state
        .reads
        .clone()
        .acquire_owned()
        .await
        .context("reader page loading has stopped")?;
    let state = state.inner.clone();
    blocking(move || {
        let _permit = permit;
        let opened = state
            .lock()
            .session
            .as_ref()
            .filter(|opened| opened.id == session)
            .cloned()
            .context("reader session is closed or no longer current")?;
        opened.read(page as usize).map(Bytes)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn close_reader_book(
    session: String,
    state: State<'_, ReaderState>,
) -> std::result::Result<(), Error> {
    let state = state.inner.clone();
    blocking(move || {
        let mut state = state.lock();
        if state
            .session
            .as_ref()
            .is_some_and(|opened| opened.id == session)
            && let Some(opened) = state.session.take()
        {
            opened.cancelled.store(true, Ordering::Release);
        }
        Ok(())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn save_reader_settings(
    settings: ReaderSettings,
    state: State<'_, ReaderState>,
) -> std::result::Result<ReaderSettings, Error> {
    settings.validate()?;
    let state = state.inner.clone();
    blocking(move || {
        let mut state = state.lock();
        let mut catalog = state.catalog.clone();
        catalog.settings = settings.clone();
        state.persist(&catalog)?;
        state.catalog = catalog;
        Ok(settings)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn save_reader_progress(
    book: String,
    page: u32,
    offset: f64,
    finished: bool,
    state: State<'_, ReaderState>,
) -> std::result::Result<(), Error> {
    let page = page as usize;
    let state = state.inner.clone();
    blocking(move || {
        ensure!(
            offset.is_finite() && (0.0..=1.0).contains(&offset),
            "reading offset must be between 0 and 1"
        );
        let mut state = state.lock();
        let mut catalog = state.catalog.clone();
        let book = catalog
            .books
            .iter_mut()
            .find(|entry| entry.id == book)
            .context("chapter is not registered in the library")?;
        ensure!(
            page < book.pages,
            "reading position is outside this chapter"
        );
        book.progress = Some(ReaderProgress {
            page,
            offset,
            finished,
        });
        state.persist(&catalog)?;
        state.catalog = catalog;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png() -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image::RgbaImage::new(3, 4)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    fn archive(path: &Path, entries: &[(&str, &[u8])]) {
        let mut archive = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, bytes) in entries {
            archive
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            archive.write_all(bytes).unwrap();
        }
        archive.finish().unwrap();
    }

    #[test]
    fn opens_natural_page_order_and_only_reads_the_requested_member() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("chapter.cbz");
        let image = png();
        archive(
            &path,
            &[
                ("page10.png", b"corrupt"),
                ("__MACOSX/._page.png", &image),
                ("page2.png", &image),
                ("ComicInfo.xml", b"metadata"),
            ],
        );
        let reader = ReaderState::at(directory.path().join("catalog.json")).unwrap();
        let library = reader.refresh(Some(directory.path().to_owned())).unwrap();
        assert_eq!(library.books[0].pages, 2);
        let mut state = reader.inner.lock();
        let opened = state.open(&library.books[0].id).unwrap();
        assert_eq!(
            opened
                .pages
                .iter()
                .map(|page| page.name.as_str())
                .collect::<Vec<_>>(),
            ["page2.png", "page10.png"]
        );
        let session = state.session.as_ref().unwrap();
        assert_eq!(session.read(0).unwrap(), image);
        assert!(session.read(1).unwrap_err().to_string().contains("format"));
        assert!(session.read(2).is_err());
    }

    #[test]
    fn refresh_preserves_identity_progress_and_unavailable_folder_history() {
        let directory = tempfile::tempdir().unwrap();
        let folder = directory.path().join("books");
        fs::create_dir(&folder).unwrap();
        archive(&folder.join("chapter.cbz"), &[("page.png", &png())]);
        fs::write(folder.join("broken.cbz"), b"not a zip").unwrap();
        let catalog = directory.path().join("catalog.json");
        let reader = ReaderState::at(catalog.clone()).unwrap();
        {
            let library = reader.refresh(Some(folder.clone())).unwrap();
            let mut state = reader.inner.lock();
            assert_eq!(library.books.len(), 2);
            assert!(
                library
                    .books
                    .iter()
                    .find(|book| book.name == "broken")
                    .unwrap()
                    .error
                    .is_some()
            );
            let book = state
                .catalog
                .books
                .iter_mut()
                .find(|book| book.name == "chapter")
                .unwrap();
            book.progress = Some(ReaderProgress {
                page: 0,
                offset: 0.4,
                finished: false,
            });
            state.catalog.settings.zoom = 1.5;
            state.persist(&state.catalog).unwrap();
        }
        fs::rename(&folder, directory.path().join("disconnected")).unwrap();
        let reloaded = ReaderState::at(catalog).unwrap();
        let library = reloaded.refresh(None).unwrap();
        let chapter = library
            .books
            .iter()
            .find(|book| book.name == "chapter")
            .unwrap();
        assert_eq!(chapter.progress.as_ref().unwrap().offset, 0.4);
        assert_eq!(library.settings.zoom, 1.5);
        assert!(chapter.error.is_some());
        assert_eq!(library.folder_errors.len(), 1);
    }

    #[test]
    fn a_removed_folder_keeps_its_files_and_its_progress_for_later() {
        let directory = tempfile::tempdir().unwrap();
        let folder = directory.path().join("books");
        fs::create_dir(&folder).unwrap();
        archive(&folder.join("chapter.cbz"), &[("page.png", &png())]);
        let reader = ReaderState::at(directory.path().join("catalog.json")).unwrap();
        let library = reader.refresh(Some(folder.clone())).unwrap();
        reader.inner.lock().catalog.books[0].progress = Some(ReaderProgress {
            page: 0,
            offset: 0.4,
            finished: false,
        });

        let removed = reader.remove(&library.folders[0]).unwrap();
        assert!(removed.folders.is_empty() && removed.books.is_empty());
        assert!(reader.refresh(None).unwrap().books.is_empty());
        assert!(folder.join("chapter.cbz").exists());

        let library = reader.refresh(Some(folder)).unwrap();
        assert_eq!(library.books[0].progress.as_ref().unwrap().offset, 0.4);
    }

    #[test]
    fn rejects_closed_sessions_and_changed_archive_versions() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("chapter.cbz");
        archive(&path, &[("page.png", &png())]);
        let reader = ReaderState::at(directory.path().join("catalog.json")).unwrap();
        let library = reader.refresh(Some(directory.path().to_owned())).unwrap();
        let mut state = reader.inner.lock();
        state.open(&library.books[0].id).unwrap();
        let previous = state.session.as_ref().unwrap().clone();
        state.open(&library.books[0].id).unwrap();
        assert!(previous.read(0).unwrap_err().to_string().contains("closed"));
        let current = state.session.as_ref().unwrap().clone();
        archive(&path, &[("page.png", &png()), ("page2.png", &png())]);
        assert!(current.read(0).unwrap_err().to_string().contains("changed"));
    }

    #[test]
    fn keeps_a_cover_until_its_archive_changes() {
        let directory = tempfile::tempdir().unwrap();
        let books = directory.path().join("books");
        fs::create_dir(&books).unwrap();
        let path = books.join("chapter.cbz");
        // A PNG by another name still reads.
        archive(&path, &[("page.jpg", &png())]);
        let reader = ReaderState::at(directory.path().join("catalog.json")).unwrap();
        let first = reader.refresh(Some(books)).unwrap().books.remove(0);
        let kept = |cover: &Option<String>| {
            directory
                .path()
                .join("reader-covers")
                .join(cover.as_ref().unwrap())
        };
        let cover = reader.cover(&first.id).unwrap();
        assert_eq!(fs::read(kept(&first.cover)).unwrap(), cover);

        archive(&path, &[("page.png", &png()), ("page2.png", &png())]);
        assert!(reader.refresh(None).unwrap().books[0].cover != first.cover);
        assert!(!kept(&first.cover).exists());
        reader.cover(&first.id).unwrap();
    }

    #[test]
    fn settings_and_image_headers_are_validated_before_use() {
        let mut settings = ReaderSettings::default();
        assert!(settings.validate().is_ok());
        settings.zoom = f64::NAN;
        assert!(settings.validate().is_err());
        settings.zoom = 9.0;
        assert!(settings.validate().is_err());
        assert!(validate_image(&png()).is_ok());
        assert!(validate_image(b"not an image").is_err());
    }
}
