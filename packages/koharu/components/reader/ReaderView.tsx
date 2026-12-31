'use client'

import {
  ArrowLeft,
  BookCheck,
  ChevronLeft,
  ChevronRight,
  Maximize,
  Minus,
  Plus,
  RefreshCw,
  SkipBack,
  SkipForward,
  SlidersHorizontal,
} from 'lucide-react'
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent,
} from 'react'
import { useTranslation } from 'react-i18next'

import {
  adjacentReaderBook,
  closeReaderBook,
  openReaderBook,
  saveReaderPosition,
  saveReaderPositionSoon,
  setReaderPage,
  updateReaderSettings,
  useReaderStore,
} from '@/lib/reader'
import type { ReaderSession } from '@koharu/ipc/protocol'
import { Button } from '@koharu/ui/components/button'

import { ReaderCover } from './ReaderCover'
import { ReaderSettingsPanel } from './ReaderSettingsPanel'
import { useReaderImages } from './useReaderImages'

import './reader.css'

type Point = { clientX: number; clientY: number }
type Zone = 'left' | 'right' | 'edge' | null

const ZOOM_STEP = 1.2
const clampZoom = (zoom: number) => Math.max(0.25, Math.min(4, zoom))

export function ReaderView({ session }: { session: ReaderSession }) {
  const { t } = useTranslation()
  const settings = useReaderStore((state) => state.settings)
  const page = useReaderStore((state) => state.page)
  const book = useReaderStore((state) => state.book)
  const books = useReaderStore((state) => state.library?.books)
  const error = useReaderStore((state) => state.error)
  const viewport = useRef<HTMLDivElement>(null)
  const root = useRef<HTMLDivElement>(null)
  const bars = useRef<HTMLDivElement>(null)
  const [panel, setPanel] = useState(false)
  const [chrome, setChrome] = useState(true)
  const [zone, setZone] = useState<Zone>(null)
  /** Whether the card after the last page shows, in the paged layouts. */
  const [ended, setEnded] = useState(false)
  const [size, setSize] = useState({ width: 800, height: 600 })
  const [dimensions, setDimensions] = useState<Record<number, { width: number; height: number }>>(
    {},
  )
  const [gestureZoom, setGestureZoom] = useState<number | null>(null)
  const pendingAnchor = useRef<{ page: number; top: number } | null>(null)
  const webtoon = settings.layout === 'webtoon'
  const rtl = settings.direction === 'rtl' && !webtoon
  const zoom = gestureZoom ?? settings.zoom
  const last = session.pages.length - 1
  const pages =
    settings.layout === 'spread' && page > 0 && page + 1 < session.pages.length
      ? [page, page + 1]
      : [page]
  const { images, errors } = useReaderImages(session, page, pages.length)
  const previousBook = useMemo(
    () => (book && books ? adjacentReaderBook(books, book, false) : undefined),
    [books, book],
  )
  const nextBook = useMemo(
    () => (book && books ? adjacentReaderBook(books, book, true) : undefined),
    [books, book],
  )

  /** Where the page turned to is first seen: its end when reading back into it. */
  const landing = useRef<'start' | 'end'>('start')
  const navigate = useCallback(
    (index: number, land: 'start' | 'end' = 'start') => {
      const next = Math.max(0, Math.min(last, index))
      landing.current = land
      setEnded(false)
      setReaderPage(next)
      if (webtoon)
        viewport.current
          ?.querySelector<HTMLElement>(`[data-reader-page="${next}"]`)
          ?.scrollIntoView({ block: 'start' })
      saveReaderPositionSoon()
    },
    [last, webtoon],
  )

  useLayoutEffect(() => {
    const element = viewport.current
    if (webtoon || !element) return
    element.scrollTop = landing.current === 'end' ? element.scrollHeight : 0
    element.scrollLeft = rtl ? element.scrollWidth : 0
  }, [page, ended, webtoon, rtl])

  const turn = useCallback(
    (forward: boolean, land: 'start' | 'end' = 'start') => {
      const element = viewport.current
      if (forward && page + pages.length > last) {
        if (webtoon) element?.scrollTo({ top: element.scrollHeight })
        else if (ended) {
          if (nextBook) void openReaderBook(nextBook)
        } else {
          setEnded(true)
          void saveReaderPosition(true)
        }
        return
      }
      if (!forward && ended) {
        navigate(page, land)
        return
      }
      const step = settings.layout === 'spread' ? (forward && page === 0 ? 1 : 2) : 1
      navigate(page + (forward ? step : -step), land)
    },
    [ended, last, navigate, nextBook, page, pages.length, settings.layout, webtoon],
  )

  /** Scrolls while the page has more to show that way, then turns it. */
  const advance = useCallback(
    (forward: boolean, amount: number) => {
      const element = viewport.current
      if (!element) return
      const room = forward
        ? element.scrollHeight - element.clientHeight - element.scrollTop
        : element.scrollTop
      if (webtoon || room > 1)
        element.scrollBy({ top: forward ? amount : -amount, behavior: 'smooth' })
      else turn(forward, forward ? 'start' : 'end')
    },
    [turn, webtoon],
  )

  const currentZoom = useRef(zoom)
  currentZoom.current = zoom
  const mouse = useRef<Point | null>(null)
  const zoomPoint = useRef<{ x: number; y: number; left: number; top: number } | null>(null)
  const zoomSave = useRef<ReturnType<typeof setTimeout>>(undefined)
  /** Zooms keeping what is under `point` in place, or under the view's middle without one. */
  const zoomTo = useCallback(
    (value: number, point?: Point | null) => {
      const element = viewport.current
      if (element && !webtoon) {
        const bounds = element.getBoundingClientRect()
        const x = point ? point.clientX - bounds.left : bounds.width / 2
        const y = point ? point.clientY - bounds.top : bounds.height / 2
        zoomPoint.current = {
          x,
          y,
          left: (element.scrollLeft + x) / element.scrollWidth,
          top: (element.scrollTop + y) / element.scrollHeight,
        }
      }
      currentZoom.current = clampZoom(value)
      setGestureZoom(currentZoom.current)
      clearTimeout(zoomSave.current)
      zoomSave.current = setTimeout(() => {
        void updateReaderSettings({ zoom: currentZoom.current })
        setGestureZoom(null)
      }, 250)
    },
    [webtoon],
  )
  useLayoutEffect(() => {
    const element = viewport.current
    const point = zoomPoint.current
    zoomPoint.current = null
    if (!element || !point) return
    element.scrollLeft = point.left * element.scrollWidth - point.x
    element.scrollTop = point.top * element.scrollHeight - point.y
  }, [zoom])

  const hiding = useRef<ReturnType<typeof setTimeout>>(undefined)
  /** Shows the bars, which hide again once they aren't used. */
  const wake = useCallback(() => {
    setChrome(true)
    clearTimeout(hiding.current)
    const hide = () => {
      const used =
        bars.current?.contains(document.activeElement) ||
        [...(bars.current?.children ?? [])].some((bar) => bar.matches(':hover'))
      if (used) hiding.current = setTimeout(hide, 1000)
      else setChrome(false)
    }
    hiding.current = setTimeout(hide, 2500)
  }, [])
  const toggleChrome = useCallback(() => {
    clearTimeout(hiding.current)
    if (chrome) setChrome(false)
    else wake()
  }, [chrome, wake])
  useEffect(() => {
    wake()
    return () => clearTimeout(hiding.current)
  }, [wake])

  // The page around this view, so opening the next chapter stays in full screen.
  const fullscreen = useCallback(() => {
    const action = document.fullscreenElement
      ? document.exitFullscreen()
      : root.current?.parentElement?.requestFullscreen()
    void action?.catch(() => useReaderStore.setState({ error: t('library.fullscreenUnavailable') }))
  }, [t])

  const leave = useCallback(() => {
    if (document.fullscreenElement) void document.exitFullscreen().catch(() => undefined)
    void closeReaderBook()
  }, [])

  useEffect(() => {
    const element = viewport.current
    if (!element) return
    const observer = new ResizeObserver(() =>
      setSize({ width: element.clientWidth, height: element.clientHeight }),
    )
    observer.observe(element)
    return () => observer.disconnect()
  }, [])

  const measure = useCallback(
    (index: number, img: HTMLImageElement) =>
      setDimensions((previous) =>
        previous[index]?.width === img.naturalWidth && previous[index]?.height === img.naturalHeight
          ? previous
          : { ...previous, [index]: { width: img.naturalWidth, height: img.naturalHeight } },
      ),
    [],
  )
  // A page turned to already has its size, so it doesn't jump as it shows.
  useEffect(() => {
    if (webtoon) return
    for (const [index, url] of Object.entries(images)) {
      if (dimensions[Number(index)]) continue
      const img = new Image()
      img.onload = () => measure(Number(index), img)
      img.src = url
    }
  }, [dimensions, images, measure, webtoon])

  useLayoutEffect(() => {
    const anchor = pendingAnchor.current
    const container = viewport.current
    if (!webtoon || !container) return
    const position = useReaderStore.getState()
    const element = container.querySelector<HTMLElement>(
      `[data-reader-page="${anchor?.page ?? position.page}"]`,
    )
    if (element)
      container.scrollTop = anchor
        ? element.offsetTop - anchor.top
        : element.offsetTop + element.offsetHeight * position.offset
    pendingAnchor.current = null
  }, [dimensions, webtoon, zoom, size.width, session.id])

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const { key, code } = event
      const target = event.target instanceof HTMLElement ? event.target : null
      if (
        panel ||
        event.ctrlKey ||
        event.altKey ||
        event.metaKey ||
        target?.closest('input, select, textarea, [contenteditable], [role="dialog"]') ||
        // A focused button keeps the keys that press it.
        ([' ', 'Enter'].includes(key) && target?.closest('button, a'))
      )
        return
      const element = viewport.current
      const horizontal = !!element && element.scrollWidth > element.clientWidth + 1
      const run = {
        ArrowUp: () => advance(false, size.height * 0.3),
        ArrowDown: () => advance(true, size.height * 0.3),
        ArrowLeft: () =>
          horizontal ? element.scrollBy({ left: -160, behavior: 'smooth' }) : turn(rtl),
        ArrowRight: () =>
          horizontal ? element.scrollBy({ left: 160, behavior: 'smooth' }) : turn(!rtl),
        ' ': () => advance(!event.shiftKey, size.height * 0.85),
        PageDown: () => turn(true),
        PageUp: () => turn(false),
        Home: () => navigate(0),
        End: () => navigate(last),
        Escape: () => (document.fullscreenElement ? fullscreen() : leave()),
        '+': () => zoomTo(currentZoom.current * ZOOM_STEP, mouse.current),
        '=': () => zoomTo(currentZoom.current * ZOOM_STEP, mouse.current),
        '-': () => zoomTo(currentZoom.current / ZOOM_STEP, mouse.current),
        '0': () => zoomTo(1),
        '?': () => setPanel(true),
        '1': () => void updateReaderSettings({ layout: 'single' }),
        '2': () => void updateReaderSettings({ layout: 'spread' }),
        '3': () => void updateReaderSettings({ layout: 'webtoon' }),
      }[key]
      // By their place on the keyboard, so they work in every keyboard language.
      const letter = {
        KeyF: fullscreen,
        KeyM: toggleChrome,
        KeyN: () => nextBook && void openReaderBook(nextBook),
        KeyP: () => previousBook && void openReaderBook(previousBook),
      }[code]
      const action = run ?? letter
      if (!action) return
      event.preventDefault()
      action()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [
    advance,
    fullscreen,
    last,
    leave,
    navigate,
    nextBook,
    panel,
    previousBook,
    rtl,
    size.height,
    toggleChrome,
    turn,
    zoomTo,
  ])

  const wheel = useRef({ scrolled: 0, turned: 0 })
  useEffect(() => {
    const element = viewport.current
    if (!element) return
    // React's own wheel listener can't stop the browser from zooming the app.
    const onWheel = (event: WheelEvent) => {
      if (event.ctrlKey) {
        event.preventDefault()
        zoomTo(currentZoom.current * Math.exp(-event.deltaY * 0.002), event)
        return
      }
      if (webtoon || Math.abs(event.deltaY) < 8 || Math.abs(event.deltaX) > Math.abs(event.deltaY))
        return
      const forward = event.deltaY > 0
      const now = performance.now()
      const room = forward
        ? element.scrollHeight - element.clientHeight - element.scrollTop
        : element.scrollTop
      if (room > 1) {
        wheel.current.scrolled = now
        return
      }
      event.preventDefault()
      // The rest of the scroll that reached the page's end doesn't turn it, and one flick turns
      // one page.
      if (now - wheel.current.scrolled < 250 || now - wheel.current.turned < 250) return
      wheel.current.turned = now
      turn(forward, forward ? 'start' : 'end')
    }
    // A mouse's side buttons turn pages instead of leaving the app's own page.
    const onSideButton = (event: MouseEvent) => {
      if (event.button !== 3 && event.button !== 4) return
      event.preventDefault()
      if (event.type === 'mouseup') turn(event.button === 4)
    }
    element.addEventListener('wheel', onWheel, { passive: false })
    window.addEventListener('mousedown', onSideButton)
    window.addEventListener('mouseup', onSideButton)
    return () => {
      element.removeEventListener('wheel', onWheel)
      window.removeEventListener('mousedown', onSideButton)
      window.removeEventListener('mouseup', onSideButton)
    }
  }, [turn, webtoon, zoomTo])

  useEffect(() => {
    const save = () => {
      void saveReaderPosition()
    }
    window.addEventListener('pagehide', save)
    return () => window.removeEventListener('pagehide', save)
  }, [])

  /** The part of the view a click would act on. */
  const zoneAt = (element: HTMLElement, point: Point): Zone => {
    const bounds = element.getBoundingClientRect()
    const y = point.clientY - bounds.top
    if (y < 72 || y > bounds.height - 88) return 'edge'
    if (webtoon || element.scrollWidth > element.clientWidth + 1) return null
    const x = (point.clientX - bounds.left) / bounds.width
    return x < 0.3 ? 'left' : x > 0.7 ? 'right' : null
  }

  const pointers = useRef(new Map<number, { x: number; y: number }>())
  const gesture = useRef({ x: 0, y: 0, left: 0, top: 0, distance: 0, zoom: 1, pinched: false })
  const pointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || (event.target as HTMLElement).closest('button')) return
    pointers.current.set(event.pointerId, { x: event.clientX, y: event.clientY })
    if (pointers.current.size === 1)
      gesture.current = {
        x: event.clientX,
        y: event.clientY,
        left: event.currentTarget.scrollLeft,
        top: event.currentTarget.scrollTop,
        distance: 0,
        zoom,
        pinched: false,
      }
    if (pointers.current.size === 2) {
      const [a, b] = [...pointers.current.values()]
      gesture.current.distance = Math.hypot(a.x - b.x, a.y - b.y)
      gesture.current.zoom = zoom
      gesture.current.pinched = true
    }
    event.currentTarget.setPointerCapture(event.pointerId)
  }
  const pointerMove = (event: PointerEvent<HTMLDivElement>) => {
    if (event.pointerType === 'mouse') {
      mouse.current = { clientX: event.clientX, clientY: event.clientY }
      const over = zoneAt(event.currentTarget, event)
      setZone(over)
      if (over === 'edge') wake()
    }
    if (!pointers.current.has(event.pointerId)) return
    pointers.current.set(event.pointerId, { x: event.clientX, y: event.clientY })
    if (pointers.current.size === 2 && gesture.current.distance) {
      const [a, b] = [...pointers.current.values()]
      zoomTo((gesture.current.zoom * Math.hypot(a.x - b.x, a.y - b.y)) / gesture.current.distance, {
        clientX: (a.x + b.x) / 2,
        clientY: (a.y + b.y) / 2,
      })
    } else if (!gesture.current.pinched && (event.pointerType === 'mouse' || !webtoon)) {
      event.currentTarget.scrollLeft = gesture.current.left - event.clientX + gesture.current.x
      event.currentTarget.scrollTop = gesture.current.top - event.clientY + gesture.current.y
    }
  }
  const pointerUp = (event: PointerEvent<HTMLDivElement>, cancelled = false) => {
    if (!pointers.current.has(event.pointerId)) return
    pointers.current.delete(event.pointerId)
    if (gesture.current.pinched || cancelled) return
    const dx = event.clientX - gesture.current.x
    const dy = event.clientY - gesture.current.y
    const fits = event.currentTarget.scrollWidth <= event.currentTarget.clientWidth + 1
    if (!webtoon && fits && Math.abs(dx) > 50 && Math.abs(dx) > Math.abs(dy) * 1.5)
      turn(dx < 0 !== rtl)
    else if (Math.abs(dx) < 8 && Math.abs(dy) < 8) {
      const over = zoneAt(event.currentTarget, event)
      if (over === 'left' || over === 'right') turn((over === 'right') !== rtl)
      else toggleChrome()
    }
  }

  const finishedAtEnd = useRef(false)
  const onScroll = () => {
    if (!webtoon || !viewport.current) return
    const container = viewport.current
    const marker = container.scrollTop + 4
    const elements = container.querySelectorAll<HTMLElement>('[data-reader-page]')
    const current = [...elements].find(
      (element) => element.offsetTop + element.offsetHeight > marker,
    )
    if (current)
      setReaderPage(
        Number(current.dataset.readerPage),
        Math.max(0, Math.min(1, (container.scrollTop - current.offsetTop) / current.offsetHeight)),
      )
    if (
      !finishedAtEnd.current &&
      container.scrollHeight - container.clientHeight - container.scrollTop < 40
    ) {
      finishedAtEnd.current = true
      void saveReaderPosition(true)
    }
  }

  const image = (index: number, continuous = false) => {
    const natural = dimensions[index] ?? { width: 750, height: 1000 }
    const availableWidth = continuous ? size.width : size.width / pages.length
    const scale = continuous
      ? availableWidth / natural.width
      : settings.fit === 'original'
        ? 1
        : settings.fit === 'width'
          ? availableWidth / natural.width
          : settings.fit === 'height'
            ? size.height / natural.height
            : Math.min(availableWidth / natural.width, size.height / natural.height)
    const width = Math.max(1, natural.width * scale * zoom)
    return (
      <div
        key={index}
        data-reader-page={index}
        className={continuous ? 'reader-webtoon-page' : 'reader-paged-image'}
        style={{ width, height: (natural.height / natural.width) * width }}
      >
        {images[index] ? (
          <img
            draggable={false}
            src={images[index]}
            alt={t('library.page', { page: index + 1 })}
            onLoad={(event) => {
              const container = viewport.current
              const current = useReaderStore.getState().page
              const anchor = container?.querySelector<HTMLElement>(
                `[data-reader-page="${current}"]`,
              )
              if (continuous && anchor && container)
                pendingAnchor.current = {
                  page: current,
                  top: anchor.offsetTop - container.scrollTop,
                }
              measure(index, event.currentTarget)
            }}
          />
        ) : (
          <span className={errors[index] ? 'reader-error' : 'reader-page-loading'}>
            {errors[index] ?? t('library.page', { page: index + 1 })}
          </span>
        )}
      </div>
    )
  }

  const end = (
    <section className='reader-end' aria-label={t('library.endOfChapter')}>
      <h2>{t('library.endOfChapter')}</h2>
      {nextBook ? (
        <>
          <span className='reader-end-cover'>
            <ReaderCover key={nextBook.id} book={nextBook} />
          </span>
          <p>{nextBook.name.replace(/\.cbz$/i, '')}</p>
          <Button size='lg' onClick={() => void openReaderBook(nextBook)}>
            {t('library.nextChapter')}
            <SkipForward />
          </Button>
        </>
      ) : (
        <p>{t('library.lastChapter')}</p>
      )}
      <div>
        <Button variant='outline' onClick={leave}>
          <ArrowLeft />
          {t('library.backToLibrary')}
        </Button>
        <Button
          variant='outline'
          onClick={() => void saveReaderPosition(!book?.progress?.finished)}
        >
          <BookCheck />
          {t(book?.progress?.finished ? 'library.markUnread' : 'library.markFinished')}
        </Button>
      </div>
    </section>
  )

  const shownPages = pages.length === 2 && !ended ? `${page + 1}–${page + 2}` : String(page + 1)
  const Forward = rtl ? ChevronLeft : ChevronRight
  const Backward = rtl ? ChevronRight : ChevronLeft
  const ForwardChapter = rtl ? SkipBack : SkipForward
  const BackwardChapter = rtl ? SkipForward : SkipBack

  return (
    <div ref={root} className='reader-view' onPointerLeave={() => setZone(null)}>
      <div
        ref={viewport}
        className={`reader-viewport ${webtoon ? 'is-webtoon' : 'is-paged'} ${zoom > 1 ? 'is-zoomed' : ''}`}
        data-zone={zone}
        onScroll={onScroll}
        onScrollEnd={saveReaderPositionSoon}
        onPointerDown={pointerDown}
        onPointerMove={pointerMove}
        onPointerUp={(event) => pointerUp(event)}
        onPointerCancel={(event) => pointerUp(event, true)}
        onDoubleClick={(event) => {
          const over = zoneAt(event.currentTarget, event)
          if (over !== 'left' && over !== 'right') zoomTo(currentZoom.current > 1 ? 1 : 2, event)
        }}
      >
        {webtoon ? (
          <div className='reader-webtoon-strip'>
            {session.pages.map((_, index) => image(index, true))}
            {end}
          </div>
        ) : (
          <div className={`reader-page-spread ${rtl ? 'is-rtl' : ''}`}>
            {ended ? end : pages.map((index) => image(index))}
          </div>
        )}
      </div>
      {(zone === 'left' || zone === 'right') && (
        <span className={`reader-turn is-${zone}`} aria-hidden='true'>
          {zone === 'left' ? <ChevronLeft /> : <ChevronRight />}
        </span>
      )}
      <div
        ref={bars}
        className={`reader-chrome ${chrome ? '' : 'is-hidden'}`}
        inert={!chrome}
        // A clicked button doesn't take the keys away from reading.
        onMouseDown={(event) => {
          if ((event.target as HTMLElement).closest('button')) event.preventDefault()
        }}
      >
        <header className='reader-topbar'>
          <Button variant='ghost' onClick={leave}>
            <ArrowLeft />
            {t('library.title')}
          </Button>
          <h1 title={session.name}>{session.name.replace(/\.cbz$/i, '')}</h1>
          <Button
            variant='ghost'
            size='icon'
            aria-label={t('library.fullscreen')}
            title={`${t('library.fullscreen')} (F)`}
            onClick={fullscreen}
          >
            <Maximize />
          </Button>
          <Button
            variant='ghost'
            aria-label={t('library.settings')}
            data-reader-settings-trigger
            onClick={() => setPanel(true)}
          >
            <SlidersHorizontal />
            <span className='reader-settings-label'>{t('library.settings')}</span>
          </Button>
        </header>
        <footer className='reader-bottombar'>
          <div className='reader-pages' dir={rtl ? 'rtl' : 'ltr'}>
            <Button
              variant='ghost'
              size='icon'
              aria-label={t('library.previousChapter')}
              title={previousBook ? `${previousBook.name} (P)` : t('library.previousChapter')}
              disabled={!previousBook}
              onClick={() => previousBook && void openReaderBook(previousBook)}
            >
              <BackwardChapter />
            </Button>
            <Button
              variant='ghost'
              size='icon'
              aria-label={t('library.previous')}
              title={t('library.previous')}
              disabled={page === 0 && !ended}
              onClick={() => turn(false)}
            >
              <Backward />
            </Button>
            <input
              type='range'
              min='0'
              max={last}
              value={page}
              aria-label={t('library.goToPage')}
              onChange={(event) => navigate(Number(event.target.value))}
              onPointerUp={(event) => event.currentTarget.blur()}
            />
            <label className='reader-page-number' dir='ltr'>
              <input
                key={shownPages}
                inputMode='numeric'
                role='spinbutton'
                aria-valuemin={1}
                aria-valuemax={session.pages.length}
                aria-valuenow={page + 1}
                defaultValue={shownPages}
                aria-label={t('library.pageNumber')}
                onFocus={(event) => event.currentTarget.select()}
                onBlur={(event) => {
                  event.currentTarget.value = shownPages
                }}
                onKeyDown={(event) => {
                  const wanted = Number.parseInt(event.currentTarget.value, 10)
                  if (event.key === 'Enter' && Number.isFinite(wanted)) navigate(wanted - 1)
                  if (event.key === 'Enter' || event.key === 'Escape') event.currentTarget.blur()
                }}
              />
              <span>/ {session.pages.length}</span>
            </label>
            <Button
              variant='ghost'
              size='icon'
              aria-label={t('library.next')}
              title={t('library.next')}
              disabled={ended}
              onClick={() => turn(true)}
            >
              <Forward />
            </Button>
            <Button
              variant='ghost'
              size='icon'
              aria-label={t('library.nextChapter')}
              title={nextBook ? `${nextBook.name} (N)` : t('library.nextChapter')}
              disabled={!nextBook}
              onClick={() => nextBook && void openReaderBook(nextBook)}
            >
              <ForwardChapter />
            </Button>
          </div>
          <span className='reader-bottom-separator' />
          <Button
            variant='ghost'
            size='icon'
            aria-label={t('library.zoomOut')}
            title={`${t('library.zoomOut')} (−)`}
            onClick={() => zoomTo(currentZoom.current / ZOOM_STEP)}
          >
            <Minus />
          </Button>
          <button
            type='button'
            className='reader-zoom-label'
            aria-label={t('library.resetZoom')}
            title={`${t('library.resetZoom')} (0)`}
            onClick={() => zoomTo(1)}
          >
            {Math.round(zoom * 100)}%
          </button>
          <Button
            variant='ghost'
            size='icon'
            aria-label={t('library.zoomIn')}
            title={`${t('library.zoomIn')} (+)`}
            onClick={() => zoomTo(currentZoom.current * ZOOM_STEP)}
          >
            <Plus />
          </Button>
        </footer>
      </div>
      {!chrome && (
        <span className='reader-position' dir={rtl ? 'rtl' : 'ltr'} aria-hidden='true'>
          <span style={{ width: `${((page + pages.length) / session.pages.length) * 100}%` }} />
        </span>
      )}
      {(error || errors[page]) && (
        <div className='reader-view-error' role='alert'>
          <p>{error ?? errors[page]}</p>
          {book && (
            <Button variant='outline' size='sm' onClick={() => void openReaderBook(book)}>
              <RefreshCw />
              {t('library.reload')}
            </Button>
          )}
        </div>
      )}
      <ReaderSettingsPanel open={panel} onOpenChange={setPanel} container={root} />
    </div>
  )
}
