'use client'

import {
  ArrowDown,
  ArrowUp,
  BookCheck,
  BookOpen,
  BookOpenText,
  Check,
  CircleDashed,
  Folder,
  FolderPlus,
  GalleryVerticalEnd,
  Image,
  LibraryBig,
  LoaderCircle,
  PanelBottom,
  PanelLeft,
  RefreshCw,
  Search,
  TriangleAlert,
  X,
} from 'lucide-react'
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { moveCardFocus } from '@/lib/cardGrid'
import {
  addReaderFolder,
  closeReaderBook,
  loadReaderLibrary,
  openReaderBook,
  refreshReaderLibrary,
  removeReaderFolder,
  sortReaderBooks,
  type ReaderSort,
  useLibraryView,
  useReaderStore,
} from '@/lib/reader'
import type { ReaderBook } from '@koharu/ipc/protocol'
import { Button } from '@koharu/ui/components/button'

import { ReaderCover } from './ReaderCover'
import { ReaderView } from './ReaderView'

import './library.css'

const filters = [
  { value: 'all', icon: LibraryBig, holds: () => true },
  {
    value: 'reading',
    icon: BookOpenText,
    holds: ({ progress }: ReaderBook) => !!progress && !progress.finished,
  },
  { value: 'unread', icon: CircleDashed, holds: ({ progress }: ReaderBook) => !progress },
  { value: 'finished', icon: BookCheck, holds: ({ progress }: ReaderBook) => !!progress?.finished },
] as const

const title = (book: ReaderBook) => book.name.replace(/\.cbz$/i, '')
const read = (book: ReaderBook) =>
  `${(((book.progress?.page ?? 0) + 1) / Math.max(1, book.pages)) * 100}%`

export function LibraryPage() {
  const { t } = useTranslation()
  const library = useReaderStore((state) => state.library)
  const session = useReaderStore((state) => state.session)
  const busy = useReaderStore((state) => state.busy)
  const opening = useReaderStore((state) => state.opening)
  const error = useReaderStore((state) => state.error)
  const { cardSize, caption, sort, descending } = useLibraryView()
  const [search, setSearch] = useState('')
  const [folder, setFolder] = useState('')
  const [filter, setFilter] = useState<(typeof filters)[number]['value']>('all')
  const [foldersOpen, setFoldersOpen] = useState(false)
  const [desktopFoldersOpen, setDesktopFoldersOpen] = useState(true)
  const [narrow, setNarrow] = useState(false)
  const libraryViewport = useRef<HTMLDivElement>(null)
  const libraryScroll = useRef(0)
  const searchBox = useRef<HTMLInputElement>(null)
  const lastBook = useRef<string | null>(null)
  const shown = !session && !opening

  useLayoutEffect(() => {
    const viewport = libraryViewport.current
    if (!shown || !viewport) return
    viewport.scrollTop = libraryScroll.current
    // The arrow keys go on from the chapter just read.
    if (lastBook.current)
      viewport
        .querySelector<HTMLElement>(
          `.reader-book-grid [data-book="${CSS.escape(lastBook.current)}"]`,
        )
        ?.focus({ preventScroll: true })
  }, [shown])

  useEffect(() => {
    if (session) lastBook.current = useReaderStore.getState().book?.id ?? null
  }, [session])

  useEffect(() => {
    const media = window.matchMedia('(max-width:800px)')
    const update = () => setNarrow(media.matches)
    update()
    media.addEventListener('change', update)
    return () => media.removeEventListener('change', update)
  }, [])

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.code !== 'KeyF' || !searchBox.current) return
      event.preventDefault()
      searchBox.current.focus()
      searchBox.current.select()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])

  useEffect(() => {
    if (!useReaderStore.getState().library) void loadReaderLibrary()
    return () => {
      void closeReaderBook()
    }
  }, [])

  const books = useMemo(
    () =>
      sortReaderBooks(
        (library?.books ?? []).filter(
          (book) =>
            (!folder || book.folder === folder) &&
            book.name.toLocaleLowerCase().includes(search.toLocaleLowerCase()) &&
            filters.find(({ value }) => value === filter)!.holds(book),
        ),
        sort,
        descending,
      ),
    [library, folder, search, filter, sort, descending],
  )
  const counts = useMemo(() => {
    const all = library?.books ?? []
    const folders = new Map<string, number>()
    for (const book of all) folders.set(book.folder, (folders.get(book.folder) ?? 0) + 1)
    return { filters: filters.map(({ holds }) => all.filter(holds).length), folders }
  }, [library])
  const reading = useMemo(
    () =>
      filter === 'all' && !folder && !search
        ? sortReaderBooks((library?.books ?? []).filter(filters[1].holds), 'name', false)
        : [],
    [library, filter, folder, search],
  )

  if (session)
    return (
      <main className='reader-library'>
        <ReaderView key={session.id} session={session} />
      </main>
    )
  if (opening)
    return (
      <main className='reader-library'>
        <div className='reader-empty' role='status'>
          <LoaderCircle className='animate-spin' aria-label={t('library.loading')} />
        </div>
      </main>
    )

  return (
    <main className='reader-library'>
      <header className='reader-library-toolbar'>
        <Button
          variant='ghost'
          size='icon'
          aria-label={t('library.folders')}
          title={t('library.folders')}
          aria-expanded={narrow ? foldersOpen : desktopFoldersOpen}
          onClick={() =>
            narrow ? setFoldersOpen(!foldersOpen) : setDesktopFoldersOpen(!desktopFoldersOpen)
          }
        >
          <PanelLeft />
        </Button>
        <h1>{t('library.title')}</h1>
        <label className='reader-search'>
          <Search aria-hidden='true' />
          <input
            ref={searchBox}
            type='search'
            value={search}
            onChange={(event) => setSearch(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Escape') setSearch('')
            }}
            placeholder={t('library.search')}
            aria-label={t('library.search')}
          />
        </label>
        <Button
          variant='ghost'
          size='icon'
          disabled={busy}
          aria-label={t('library.refresh')}
          title={t('library.refresh')}
          onClick={() => void refreshReaderLibrary()}
        >
          <RefreshCw className={busy ? 'animate-spin' : ''} />
        </Button>
        <Button disabled={busy} onClick={() => void addReaderFolder()}>
          <FolderPlus />
          {t('library.addFolder')}
        </Button>
      </header>
      <div className='reader-library-body'>
        <aside
          className={`reader-library-sidebar ${foldersOpen ? 'is-open' : ''} ${desktopFoldersOpen ? '' : 'is-collapsed'}`}
          aria-label={t('library.folders')}
        >
          {filters.map(({ value, icon: Icon }, index) => (
            <button
              key={value}
              type='button'
              aria-pressed={!folder && filter === value}
              onClick={() => {
                setFolder('')
                setFilter(value)
                setFoldersOpen(false)
              }}
            >
              <Icon aria-hidden='true' />
              <span>{t(`library.filter.${value}`)}</span>
              <small>{counts.filters[index]}</small>
            </button>
          ))}
          {!!library?.folders.length && <h2>{t('library.folders')}</h2>}
          {library?.folders.map((path) => {
            const name = path.split(/[\\/]/).filter(Boolean).at(-1)
            return (
              <div key={path} className='reader-library-folder' title={path}>
                <button
                  type='button'
                  aria-pressed={folder === path}
                  onClick={() => {
                    setFolder(path)
                    setFilter('all')
                    setFoldersOpen(false)
                  }}
                >
                  <Folder aria-hidden='true' />
                  <span>{name}</span>
                  <small>{counts.folders.get(path) ?? 0}</small>
                </button>
                <button
                  type='button'
                  title={t('library.removeFolder')}
                  aria-label={`${t('library.removeFolder')}: ${name}`}
                  disabled={busy}
                  onClick={() => {
                    if (folder === path) setFolder('')
                    void removeReaderFolder(path)
                  }}
                >
                  <X aria-hidden='true' />
                </button>
              </div>
            )
          })}
        </aside>
        <div
          ref={libraryViewport}
          className='reader-library-content'
          onScroll={(event) => {
            libraryScroll.current = event.currentTarget.scrollTop
          }}
        >
          {error && (
            <p className='reader-error' role='alert'>
              {error}
            </p>
          )}
          {library?.folder_errors?.map((failure) => (
            <p className='reader-error' key={failure.path}>
              <TriangleAlert aria-hidden='true' />
              <span>
                {failure.path}: {failure.error}
              </span>
            </p>
          ))}
          {!!reading.length && (
            <section className='reader-shelf' aria-label={t('library.filter.reading')}>
              <h2>{t('library.filter.reading')}</h2>
              <div onKeyDown={(event) => moveCardFocus(event, 'button:enabled')}>
                {reading.map((book) => (
                  <button
                    key={book.id}
                    type='button'
                    disabled={!!book.error}
                    title={book.error ?? book.name}
                    onClick={() => void openReaderBook(book)}
                  >
                    <span className='reader-shelf-cover'>
                      <ReaderCover key={book.cover} book={book} />
                    </span>
                    <span className='reader-shelf-text'>
                      <strong>{title(book)}</strong>
                      <span>
                        {t('library.pageOf', {
                          page: (book.progress?.page ?? 0) + 1,
                          total: book.pages,
                        })}
                      </span>
                      <span className='reader-track'>
                        <span style={{ width: read(book) }} />
                      </span>
                    </span>
                  </button>
                ))}
              </div>
            </section>
          )}
          <div className='reader-library-controls'>
            <h2>
              {folder
                ? folder.split(/[\\/]/).filter(Boolean).at(-1)
                : t(`library.filter.${filter}`)}
            </h2>
            <span className='reader-library-count'>
              {t('library.bookCount', { count: books.length })}
            </span>
            <select
              aria-label={t('library.sortBy')}
              value={sort}
              onChange={(event) =>
                useLibraryView.setState({
                  sort: event.target.value as ReaderSort,
                  descending: false,
                })
              }
            >
              {(['name', 'added', 'pages', 'size'] as const).map((value) => (
                <option key={value} value={value}>
                  {t(`library.sort.${value}`)}
                </option>
              ))}
            </select>
            <Button
              variant='ghost'
              size='icon'
              aria-label={t(descending ? 'library.descending' : 'library.ascending')}
              title={t(descending ? 'library.descending' : 'library.ascending')}
              onClick={() => useLibraryView.setState({ descending: !descending })}
            >
              {descending ? <ArrowDown /> : <ArrowUp />}
            </Button>
            <Button
              variant='ghost'
              size='icon'
              aria-label={t(caption ? 'library.overlayCards' : 'library.captionCards')}
              title={t(caption ? 'library.overlayCards' : 'library.captionCards')}
              onClick={() => useLibraryView.setState({ caption: !caption })}
            >
              {caption ? <GalleryVerticalEnd /> : <PanelBottom />}
            </Button>
            <label className='reader-card-size' title={t('library.cardSize')}>
              <Image aria-hidden='true' />
              <input
                type='range'
                min='120'
                max='360'
                step='8'
                value={cardSize}
                aria-label={t('library.cardSize')}
                onChange={(event) =>
                  useLibraryView.setState({ cardSize: Number(event.target.value) })
                }
              />
              <Image aria-hidden='true' />
            </label>
          </div>
          {busy && !library?.books.length ? (
            <div className='reader-empty'>
              <LoaderCircle className='animate-spin' />
              <p>{t('library.loading')}</p>
            </div>
          ) : !books.length ? (
            <div className='reader-empty'>
              <BookOpen />
              <h2>{t(library?.books.length ? 'library.noMatches' : 'library.empty')}</h2>
              {!library?.books.length && <p>{t('library.emptyHint')}</p>}
              {!library?.folders.length && (
                <Button variant='outline' onClick={() => void addReaderFolder()}>
                  <FolderPlus />
                  {t('library.addFolder')}
                </Button>
              )}
            </div>
          ) : (
            <div
              className='reader-book-grid'
              style={{ gridTemplateColumns: `repeat(auto-fill, minmax(${cardSize}px, 1fr))` }}
              onKeyDown={(event) => moveCardFocus(event, 'button:enabled')}
            >
              {books.map((book) => (
                <button
                  key={book.id}
                  type='button'
                  data-book={book.id}
                  className='reader-book'
                  disabled={!!book.error}
                  title={book.error ?? book.name}
                  onClick={() => void openReaderBook(book)}
                >
                  <span className='reader-book-cover'>
                    <ReaderCover key={book.cover} book={book} />
                    {!caption && <span className='reader-book-overlay-title'>{title(book)}</span>}
                    {book.progress?.finished && (
                      <span className='reader-book-finished'>
                        <Check aria-hidden='true' />
                      </span>
                    )}
                    {book.progress && !book.progress.finished && (
                      <span className='reader-track'>
                        <span style={{ width: read(book) }} />
                      </span>
                    )}
                  </span>
                  {caption && <span className='reader-book-title'>{title(book)}</span>}
                  <span className='reader-book-meta'>
                    {book.error
                      ? t('library.unavailable')
                      : book.progress?.finished
                        ? t('library.finished')
                        : book.progress
                          ? t('library.pageOf', {
                              page: book.progress.page + 1,
                              total: book.pages,
                            })
                          : t('library.pages', { count: book.pages })}
                  </span>
                </button>
              ))}
            </div>
          )}
        </div>
      </div>
    </main>
  )
}
