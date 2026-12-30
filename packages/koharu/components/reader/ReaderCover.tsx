'use client'

import { BookOpen } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'

import { commands, type ReaderBook } from '@koharu/ipc/protocol'

/** Covers already loaded, by their names, which change with the files. */
const loaded = new Map<string, string>()

/** A chapter's cover, loaded as its card nears the view. */
export function ReaderCover({ book: { id, cover } }: { book: ReaderBook }) {
  const [url, setUrl] = useState(() => (cover ? loaded.get(cover) : undefined))
  const placeholder = useRef<SVGSVGElement>(null)

  useEffect(() => {
    if (!cover || url || !placeholder.current) return
    let shown = true
    const observer = new IntersectionObserver(
      (entries) => {
        if (!entries.some((entry) => entry.isIntersecting)) return
        observer.disconnect()
        void commands
          .getReaderCover(id)
          .then((bytes) => {
            const next =
              loaded.get(cover) ?? URL.createObjectURL(new Blob([bytes], { type: 'image/webp' }))
            loaded.set(cover, next)
            if (shown) setUrl(next)
          })
          // The card keeps its placeholder; opening the chapter says what's wrong with it.
          .catch(() => undefined)
      },
      { rootMargin: '400px' },
    )
    observer.observe(placeholder.current)
    return () => {
      shown = false
      observer.disconnect()
    }
  }, [id, cover, url])

  return url ? <img src={url} alt='' /> : <BookOpen ref={placeholder} aria-hidden='true' />
}
