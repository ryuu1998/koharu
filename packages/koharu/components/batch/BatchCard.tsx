'use client'

import { Check, FileArchive, LoaderCircle, TriangleAlert } from 'lucide-react'
import { memo } from 'react'
import { useTranslation } from 'react-i18next'

import { useBatchStore } from '@/lib/batch'
import type { BatchChapter } from '@koharu/ipc/protocol'
import { cn } from '@koharu/ui/lib/utils'

/** A chapter to pick for translation. The whole card is its checkbox. */
export const BatchCard = memo(function BatchCard({
  chapter,
  busy,
  onSelect,
}: {
  chapter: BatchChapter
  busy: boolean
  /** `range` when Shift was held, to take every chapter since the last one picked. */
  onSelect: (path: string, checked: boolean, range: boolean) => void
}) {
  const { t } = useTranslation()
  const { path } = chapter
  const checked = useBatchStore((s) => s.selected.includes(path))
  const queued = useBatchStore((s) => s.running && s.queue.includes(path))
  const done = useBatchStore((s) => !!s.exported[path])
  const status = useBatchStore((s) => s.statuses[path])
  const stopping = useBatchStore((s) => s.stopping)
  const overlay = useBatchStore((s) => s.cardLayout === 'overlay')
  const active = status === 'running' || status === 'exporting'
  const failed = !!chapter.error || status === 'failed'
  const name = chapter.name.replace(/\.cbz$/i, '')
  const caption = failed
    ? 'batch.failed'
    : active
      ? (`batch.${status}` as const)
      : done
        ? status === 'translated'
          ? 'batch.translated'
          : 'batch.alreadyTranslated'
        : status
          ? (`batch.${status}` as const)
          : queued
            ? 'batch.waiting'
            : 'batch.ready'

  return (
    <label
      className={cn('batch-card', checked && 'is-checked', active && 'is-active')}
      title={
        chapter.error ??
        [
          chapter.name,
          t(caption),
          t('batch.pages', { count: chapter.pages }),
          `${(chapter.size / 1048576).toFixed(1)} MB`,
        ].join(' · ')
      }
    >
      <input
        type='checkbox'
        checked={checked}
        disabled={busy || stopping || queued || !!chapter.error}
        aria-label={chapter.name}
        className='sr-only'
        onChange={(event) =>
          onSelect(path, event.currentTarget.checked, (event.nativeEvent as MouseEvent).shiftKey)
        }
      />
      <span className='batch-card-cover'>
        {chapter.thumbnail ? (
          <img src={chapter.thumbnail} alt='' loading='lazy' decoding='async' draggable={false} />
        ) : (
          <FileArchive className='size-8 text-muted-foreground/40' strokeWidth={1.25} />
        )}
        {overlay && <span className='batch-card-overlay'>{name}</span>}
        {failed ? (
          <span className='batch-card-status is-failed'>
            <TriangleAlert aria-hidden='true' />
            <span>{t('batch.failed')}</span>
          </span>
        ) : active ? (
          <span className='batch-card-status is-active'>
            <LoaderCircle className='motion-safe:animate-spin' aria-hidden='true' />
            <span>{t(caption)}</span>
          </span>
        ) : done ? (
          <span className='batch-card-status is-done' title={t('batch.alreadyTranslated')}>
            <Check aria-hidden='true' />
            <span>{t('batch.translated')}</span>
          </span>
        ) : null}
        {!chapter.error && (
          <span className='batch-card-check' aria-hidden='true'>
            <Check strokeWidth={3} />
          </span>
        )}
      </span>
      {!overlay && <span className='batch-card-name'>{name}</span>}
      <span className='batch-card-meta'>{t('batch.pages', { count: chapter.pages })}</span>
    </label>
  )
})
