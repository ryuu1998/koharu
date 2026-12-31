'use client'

import {
  ArrowDown,
  ArrowUp,
  BookOpen,
  FolderOpen,
  GalleryVerticalEnd,
  LoaderCircle,
  PanelBottom,
  RefreshCw,
  Search,
  SlidersHorizontal,
  TriangleAlert,
  X,
} from 'lucide-react'
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import {
  addReaderFolder,
  closeReaderBook,
  loadReaderLibrary,
  openReaderBook,
  refreshReaderLibrary,
  removeReaderFolder,
  sortReaderBooks,
  type ReaderSort,
  useReaderStore,
} from '@/lib/reader'
import { Button } from '@koharu/ui/components/button'

import { ReaderCover } from './ReaderCover'
import { ReaderView } from './ReaderView'

import './library.css'

export function LibraryPage() {
  const { t } = useTranslation()
  const library = useReaderStore((state) => state.library)
  const session = useReaderStore((state) => state.session)
  const busy = useReaderStore((state) => state.busy)
  const opening = useReaderStore((state) => state.opening)
  const error = useReaderStore((state) => state.error)
  const [search, setSearch] = useState('')
  const [folder, setFolder] = useState('')
  const [filter, setFilter] = useState<'all' | 'reading' | 'unread' | 'finished'>('all')
  const [sort, setSort] = useState<ReaderSort>('name')
  const [descending, setDescending] = useState(false)
  const [caption, setCaption] = useState(true)
  const [cardSize, setCardSize] = useState(96)
  const [foldersOpen, setFoldersOpen] = useState(false)
  const [desktopFoldersOpen, setDesktopFoldersOpen] = useState(true)
  const [narrow, setNarrow] = useState(false)
  const libraryViewport = useRef<HTMLDivElement>(null)
  const libraryScroll = useRef(0)

  useLayoutEffect(() => {
    if (!session && libraryViewport.current)
      libraryViewport.current.scrollTop = libraryScroll.current
  }, [session])

  useEffect(() => {
    const media = window.matchMedia('(max-width:800px)')
    const update = () => setNarrow(media.matches)
    update()
    media.addEventListener('change', update)
    return () => media.removeEventListener('change', update)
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
            (filter === 'all' ||
              (filter === 'finished'
                ? book.progress?.finished
                : filter === 'reading'
                  ? book.progress && !book.progress.finished
                  : !book.progress)),
        ),
        sort,
        descending,
      ),
    [library, folder, search, filter, sort, descending],
  )

  return (
    <main className='reader-library'>
      {session ? (
        <ReaderView key={session.id} session={session} />
      ) : (
        <>
          <header className='reader-library-toolbar'>
            <Button
              variant='ghost'
              size='icon-sm'
              aria-label={t('library.folders')}
              aria-expanded={narrow ? foldersOpen : desktopFoldersOpen}
              onClick={() =>
                narrow ? setFoldersOpen(!foldersOpen) : setDesktopFoldersOpen(!desktopFoldersOpen)
              }
            >
              <FolderOpen />
            </Button>
            <h1>{t('library.title')}</h1>
            <label className='reader-search'>
              <Search aria-hidden='true' />
              <input
                type='search'
                value={search}
                onChange={(event) => setSearch(event.target.value)}
                placeholder={t('library.search')}
                aria-label={t('library.search')}
              />
            </label>
            <Button
              variant='ghost'
              size='icon-sm'
              disabled={busy}
              aria-label={t('library.refresh')}
              onClick={() => void refreshReaderLibrary()}
            >
              <RefreshCw className={busy ? 'animate-spin' : ''} />
            </Button>
            <Button
              variant='outline'
              size='sm'
              disabled={busy}
              onClick={() => void addReaderFolder()}
            >
              <FolderOpen />
              {t('library.addFolder')}
            </Button>
          </header>
          <div className='reader-library-body'>
            <aside
              className={`reader-library-sidebar ${foldersOpen ? 'is-open' : ''} ${desktopFoldersOpen ? '' : 'is-collapsed'}`}
              aria-label={t('library.folders')}
            >
              {(['all', 'reading', 'unread', 'finished'] as const).map((value) => (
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
                  {t(`library.filter.${value}`)}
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
                      <FolderOpen aria-hidden='true' />
                      <span>{name}</span>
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
              <div className='reader-library-controls'>
                <label className='reader-sort'>
                  <SlidersHorizontal aria-hidden='true' />
                  <select
                    aria-label={t('library.sortBy')}
                    value={sort}
                    onChange={(event) => {
                      setSort(event.target.value as ReaderSort)
                      setDescending(false)
                    }}
                  >
                    {(['name', 'added', 'pages', 'size'] as const).map((value) => (
                      <option key={value} value={value}>
                        {t(`library.sort.${value}`)}
                      </option>
                    ))}
                  </select>
                </label>
                <Button
                  variant='ghost'
                  size='icon-sm'
                  aria-label={t(descending ? 'library.descending' : 'library.ascending')}
                  onClick={() => setDescending(!descending)}
                >
                  {descending ? <ArrowDown /> : <ArrowUp />}
                </Button>
                <span className='reader-library-count'>
                  {t('library.bookCount', { count: books.length })}
                </span>
                <Button
                  variant='ghost'
                  size='icon-sm'
                  aria-label={t(caption ? 'library.overlayCards' : 'library.captionCards')}
                  onClick={() => setCaption(!caption)}
                >
                  {caption ? <GalleryVerticalEnd /> : <PanelBottom />}
                </Button>
                <input
                  className='reader-card-slider'
                  type='range'
                  min='64'
                  max='160'
                  step='8'
                  value={cardSize}
                  aria-label={t('library.cardSize')}
                  onChange={(event) => setCardSize(Number(event.target.value))}
                />
              </div>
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
              {busy && !library?.books.length ? (
                <div className='reader-empty'>
                  <LoaderCircle className='animate-spin' />
                  <p>{t('library.loading')}</p>
                </div>
              ) : !books.length ? (
                <div className='reader-empty'>
                  <BookOpen />
                  <h2>{t(library?.books.length ? 'library.noMatches' : 'library.empty')}</h2>
                  <p>{t('library.emptyHint')}</p>
                  {!library?.folders.length && (
                    <Button variant='outline' onClick={() => void addReaderFolder()}>
                      {t('library.addFolder')}
                    </Button>
                  )}
                </div>
              ) : (
                <div
                  className='reader-book-grid'
                  style={{ gridTemplateColumns: `repeat(auto-fill, ${cardSize + 16}px)` }}
                >
                  {books.map((book) => (
                    <button
                      key={book.id}
                      type='button'
                      className={`reader-book ${caption ? 'is-caption' : 'is-overlay'}`}
                      disabled={opening || !!book.error}
                      title={book.error ?? book.name}
                      onClick={() => void openReaderBook(book)}
                    >
                      <span
                        className='reader-book-cover'
                        style={{ width: cardSize, height: (cardSize * 4) / 3 }}
                      >
                        <ReaderCover key={book.cover} book={book} />
                        {!caption && (
                          <span className='reader-book-overlay-title'>
                            {book.name.replace(/\.cbz$/i, '')}
                          </span>
                        )}
                        {book.progress && !book.progress.finished && (
                          <span
                            className='reader-book-progress'
                            style={{
                              width: `${((book.progress.page + 1) / Math.max(1, book.pages)) * 100}%`,
                            }}
                          />
                        )}
                      </span>
                      {caption && (
                        <span className='reader-book-title'>
                          {book.name.replace(/\.cbz$/i, '')}
                        </span>
                      )}
                      <span className='reader-book-meta'>
                        {book.error
                          ? t('library.unavailable')
                          : book.progress?.finished
                            ? t('library.finished')
                            : t('library.pages', { count: book.pages })}
                      </span>
                    </button>
                  ))}
                </div>
              )}
            </div>
          </div>
        </>
      )}
    </main>
  )
}
