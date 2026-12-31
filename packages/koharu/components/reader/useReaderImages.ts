'use client'

import { useEffect, useRef, useState } from 'react'

import { commands, type ReaderSession } from '@koharu/ipc/protocol'

/** Pages held past the visible ones and before them. They are held as the archive's own
 * compressed images, which the browser decodes only to show them. */
const AHEAD = 8
const BEHIND = 3

export function useReaderImages(session: ReaderSession, page: number, visiblePages = 1) {
  const cache = useRef(new Map<number, string>())
  const pending = useRef(new Set<number>())
  const current = useRef({ page, visiblePages })
  const generation = useRef({ active: true })
  const [images, setImages] = useState<Record<number, string>>({})
  const [errors, setErrors] = useState<Record<number, string>>({})
  current.current = { page, visiblePages }

  useEffect(() => {
    const token = { active: true }
    generation.current = token
    const urls = new Map<number, string>()
    cache.current = urls
    pending.current = new Set()
    setImages({})
    setErrors({})
    return () => {
      token.active = false
      urls.forEach((url) => URL.revokeObjectURL(url))
      urls.clear()
    }
  }, [session.id])

  useEffect(() => {
    const token = generation.current
    const requests = pending.current
    const urls = cache.current
    const held = (index: number) => {
      const { page, visiblePages } = current.current
      return index >= page - BEHIND && index < page + visiblePages + AHEAD
    }
    for (const [index, url] of urls) {
      if (!held(index)) {
        URL.revokeObjectURL(url)
        urls.delete(index)
      }
    }
    setImages(Object.fromEntries(urls))
    // In the order they'll be read, the pages just passed last.
    const wanted = [
      ...Array.from({ length: visiblePages + AHEAD }, (_, offset) => page + offset),
      ...Array.from({ length: BEHIND }, (_, offset) => page - 1 - offset),
    ].filter((index) => index >= 0 && index < session.pages.length)
    for (const index of wanted) {
      if (urls.has(index) || requests.has(index)) continue
      requests.add(index)
      void commands
        .getReaderPage(session.id, index)
        .then((bytes) => {
          if (!token.active || !held(index)) return
          const url = URL.createObjectURL(new Blob([bytes], { type: session.pages[index].mime }))
          urls.set(index, url)
          setImages(Object.fromEntries(urls))
        })
        .catch((error: unknown) => {
          if (token.active) setErrors((previous) => ({ ...previous, [index]: String(error) }))
        })
        .finally(() => requests.delete(index))
    }
  }, [session.id, session.pages, page, visiblePages])

  return { images, errors }
}
