'use client'

import './batch.css'
import {
  ArrowLeft,
  ArrowRight,
  FolderInput,
  FolderOutput,
  Images,
  LoaderCircle,
  Pause,
  Play,
  Settings,
  Square,
  type LucideIcon,
} from 'lucide-react'
import { useCallback, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { BatchCard } from '@/components/batch/BatchCard'
import { BatchImportDialog } from '@/components/batch/BatchImportDialog'
import { BatchQueue } from '@/components/batch/BatchQueue'
import { BatchSelectAll, BatchViewControls } from '@/components/batch/BatchViewControls'
import {
  addBatchSource,
  pauseBatch,
  resumeBatch,
  sortBatchChapters,
  startBatch,
  stopBatch,
  useBatchStore,
} from '@/lib/batch'
import { moveCardFocus } from '@/lib/cardGrid'
import { useKoharuStore } from '@/lib/store'
import { commands, type BatchSource } from '@koharu/ipc/protocol'
import { Button } from '@koharu/ui/components/button'
import { Progress } from '@koharu/ui/components/progress'
import { Switch } from '@koharu/ui/components/switch'

const folderName = (path: string) => path.split(/[\\/]/).filter(Boolean).pop()

function FolderButton({
  icon: Icon,
  label,
  path,
  busy,
  ...props
}: {
  icon: LucideIcon
  label: string
  path: string | null | undefined
  busy: boolean
} & Pick<React.ComponentProps<typeof Button>, 'aria-label' | 'disabled' | 'onClick'>) {
  return (
    <Button
      variant='outline'
      className='h-11 max-w-[260px] min-w-0 justify-start gap-2.5 px-3'
      title={label + (path ? '\n' + path : '')}
      {...props}
    >
      {busy ? (
        <LoaderCircle className='size-[18px] animate-spin' />
      ) : (
        <Icon className='size-[18px]' />
      )}
      <span className='min-w-0 text-start leading-tight'>
        <span
          className={path ? 'block text-[11px] font-normal text-muted-foreground' : 'text-[13px]'}
        >
          {label}
        </span>
        {path && <span className='block truncate text-[13px]'>{folderName(path)}</span>}
      </span>
    </Button>
  )
}

export function BatchPage() {
  const { t } = useTranslation()
  const source = useBatchStore((s) => s.source)
  const output = useBatchStore((s) => s.output)
  const selected = useBatchStore((s) => s.selected)
  const exported = useBatchStore((s) => s.exported)
  const setSource = useBatchStore((s) => s.setSource)
  const setOutput = useBatchStore((s) => s.setOutput)
  const running = useBatchStore((s) => s.running)
  const stopping = useBatchStore((s) => s.stopping)
  const pauseState = useBatchStore((s) => s.pauseState)
  const cardSize = useBatchStore((s) => s.cardSize)
  const sortBy = useBatchStore((s) => s.sortBy)
  const sortDescending = useBatchStore((s) => s.sortDescending)
  const translateLast = useBatchStore((s) => s.translateLast)
  const setTranslateLast = useBatchStore((s) => s.setTranslateLast)
  const translateNames = useBatchStore((s) => s.translateNames)
  const setTranslateNames = useBatchStore((s) => s.setTranslateNames)
  const statuses = useBatchStore((s) => s.statuses)
  const report = useBatchStore((s) => s.report)
  const completed = useBatchStore((s) => s.completedChapters)
  const total = useBatchStore((s) => s.totalChapters)
  const lastPicked = useRef<string | null>(null)
  const setBatchOpen = useKoharuStore((s) => s.setBatchOpen)
  const setSettingsOpen = useKoharuStore((s) => s.setSettingsOpen)
  const [pendingImport, setPendingImport] = useState<{
    source: BatchSource
    runId: string | null
  } | null>(null)
  const [busy, setBusy] = useState<'source' | 'output' | null>(null)
  const chapters = useMemo(
    () =>
      sortBatchChapters(source?.chapters ?? [], sortBy, sortDescending, {
        statuses,
        exported,
        selected,
      }),
    [source, sortBy, sortDescending, statuses, exported, selected],
  )
  const shown = useRef(chapters)
  shown.current = chapters
  const replacements = selected.filter((path) => exported[path]).length

  const browseSource = async () => {
    if (busy || stopping) return
    const previous = useBatchStore.getState()
    setBusy('source')
    try {
      const source = await commands.browseBatchSource()
      if (source) {
        if (previous.source)
          setPendingImport({
            source: {
              ...source,
              chapters: source.chapters.filter(
                (chapter) =>
                  !previous.source?.chapters.some((existing) => existing.path === chapter.path),
              ),
            },
            runId: previous.running ? previous.runId : null,
          })
        else setSource(source)
      }
    } finally {
      setBusy(null)
    }
  }
  const browseOutput = async () => {
    if (busy || running) return
    setBusy('output')
    try {
      const output = await commands.browseBatchOutput()
      if (output) await setOutput(output)
    } finally {
      setBusy(null)
    }
  }

  /** Shift takes every chapter from the last one picked to this one, in the order shown. */
  const pick = useCallback((path: string, checked: boolean, range: boolean) => {
    const { selected, select } = useBatchStore.getState()
    const chapters = shown.current
    const from = chapters.findIndex((chapter) => chapter.path === lastPicked.current)
    const to = chapters.findIndex((chapter) => chapter.path === path)
    const paths =
      range && from >= 0
        ? chapters
            .slice(Math.min(from, to), Math.max(from, to) + 1)
            .filter((chapter) => !chapter.error)
            .map((chapter) => chapter.path)
        : [path]
    lastPicked.current = path
    void select(
      checked ? [...selected, ...paths] : selected.filter((entry) => !paths.includes(entry)),
    ).catch(() => undefined)
  }, [])

  return (
    <main className='flex min-h-0 flex-1 flex-col overflow-hidden bg-[var(--surface-canvas)]'>
      <header className='flex shrink-0 flex-wrap items-center gap-x-3 gap-y-2 border-b border-border/70 px-5 py-3'>
        <Button
          variant='ghost'
          size='icon'
          aria-label={t('common.back')}
          title={t('common.back')}
          onClick={() => setBatchOpen(false)}
          className='-ms-2'
        >
          <ArrowLeft />
        </Button>
        <h1 className='me-3 shrink-0 text-xl font-semibold tracking-tight'>{t('batch.tab')}</h1>
        <div
          className='flex min-w-0 items-center gap-2'
          role='group'
          aria-label={t('batch.folders')}
        >
          <FolderButton
            icon={FolderInput}
            label={t(source ? 'batch.addArchives' : 'batch.source')}
            path={source?.path}
            busy={busy === 'source'}
            aria-label={t(source ? 'batch.addArchives' : 'batch.chooseSource')}
            disabled={!!busy || stopping}
            onClick={() => void browseSource().catch(() => undefined)}
          />
          <ArrowRight className='size-4 shrink-0 text-muted-foreground' aria-hidden='true' />
          <FolderButton
            icon={FolderOutput}
            label={t('batch.output')}
            path={output}
            busy={busy === 'output'}
            aria-label={t('batch.chooseOutput')}
            disabled={!!busy || running || !source}
            onClick={() => void browseOutput().catch(() => undefined)}
          />
        </div>
        <span className='flex-1' />
        <Button
          variant='ghost'
          size='icon'
          aria-label={t('menu.settings')}
          title={t('menu.settings')}
          disabled={running}
          onClick={() => setSettingsOpen(true)}
        >
          <Settings />
        </Button>
        {running ? (
          <>
            <Button
              variant='outline'
              className='h-10 px-4'
              disabled={stopping}
              onClick={() =>
                void (pauseState === 'playing' ? pauseBatch() : resumeBatch()).catch(
                  () => undefined,
                )
              }
            >
              {pauseState === 'playing' ? <Pause /> : <Play />}
              {t(pauseState === 'playing' ? 'batch.pause' : 'batch.resume')}
            </Button>
            <Button
              variant='outline'
              className='h-10 min-w-28 px-4'
              disabled={stopping}
              onClick={() => void stopBatch().catch(() => undefined)}
            >
              <Square />
              {t(stopping ? 'batch.stopping' : 'activity.stop')}
            </Button>
          </>
        ) : (
          <Button
            className='h-10 px-5 text-sm font-semibold'
            disabled={!!busy || !selected.length || !output}
            onClick={() => void startBatch().catch(() => undefined)}
          >
            <Play />
            {t(
              replacements === selected.length && replacements > 0
                ? 'batch.retranslate'
                : 'batch.translate',
              { count: selected.length },
            )}
          </Button>
        )}
      </header>
      {running && (
        <div className='flex shrink-0 items-center gap-4 border-b border-border/70 bg-[var(--surface-panel)] px-5 py-2.5 text-[13px]'>
          <span className='font-medium tabular-nums'>
            {t('batch.chapterCount', { count: completed, total })}
          </span>
          <Progress
            value={total ? (completed / total) * 100 : 0}
            aria-label={t('batch.progress')}
            className='flex-1 [&_[data-slot=progress-track]]:h-2'
          />
        </div>
      )}
      {!running && report && (
        <p
          role='status'
          className='shrink-0 border-b border-border/70 bg-[var(--surface-panel)] px-5 py-2.5 text-[13px]'
        >
          {report.stopped && <span className='me-2 font-semibold'>{t('batch.stopped')}</span>}
          {t('batch.summary', {
            completed: report.completed,
            skipped: report.skipped,
            failed: report.failures.length,
          })}
        </p>
      )}
      {pendingImport && output && (
        <BatchImportDialog
          source={pendingImport.source}
          currentOutput={output}
          onClose={() => setPendingImport(null)}
          onImport={async (destination) => {
            await addBatchSource(pendingImport.source, destination, pendingImport.runId)
            setPendingImport(null)
          }}
        />
      )}
      <div className='flex min-h-0 flex-1 flex-col min-[800px]:flex-row'>
        <section className='flex min-h-0 min-w-0 flex-1 flex-col' aria-label={t('batch.chapters')}>
          {!!chapters.length && (
            <div
              className='flex shrink-0 flex-wrap items-center gap-x-2 gap-y-2 px-6 pt-4 pb-2 text-[13px]'
              role='toolbar'
              aria-label={t('batch.toolbar')}
            >
              <BatchSelectAll busy={!!busy} />
              <span className='ms-2 text-muted-foreground tabular-nums'>
                {t('batch.selected', { count: selected.length, total: chapters.length })}
              </span>
              {!running && replacements > 0 && (
                <span className='ms-2 text-primary'>
                  {t('batch.replacing', { count: replacements })}
                </span>
              )}
              <span className='flex-1' />
              <label
                title={t('batch.translateNamesHint')}
                className='me-2 flex cursor-pointer items-center gap-2'
              >
                <Switch
                  size='sm'
                  checked={translateNames}
                  disabled={running}
                  onCheckedChange={setTranslateNames}
                />
                {t('batch.translateNames')}
              </label>
              <label
                title={t('batch.translateLastHint')}
                className='me-2 flex cursor-pointer items-center gap-2'
              >
                <Switch
                  size='sm'
                  checked={translateLast}
                  disabled={running}
                  onCheckedChange={setTranslateLast}
                />
                {t('batch.translateLast')}
              </label>
              <BatchViewControls />
            </div>
          )}
          <div className='min-h-0 flex-1 overflow-y-auto px-6 pt-3 pb-8'>
            {!chapters.length ? (
              <div className='flex h-full min-h-72 flex-col items-center justify-center gap-3 text-center'>
                <Images className='size-10 text-muted-foreground' strokeWidth={1.5} />
                <h2 className='text-lg font-semibold'>
                  {t(source ? 'batch.emptyFolder' : 'batch.emptyTitle')}
                </h2>
                <p className='max-w-[36em] text-sm text-muted-foreground'>
                  {t(source ? 'batch.emptyFolderHint' : 'batch.emptyHint')}
                </p>
                <Button
                  className='mt-2 h-10 px-5'
                  disabled={!!busy}
                  onClick={() => void browseSource().catch(() => undefined)}
                >
                  <FolderInput />
                  {t('batch.chooseSource')}
                </Button>
              </div>
            ) : (
              <div
                className='batch-grid'
                style={{ gridTemplateColumns: `repeat(auto-fill, minmax(${cardSize}px, 1fr))` }}
                onKeyDown={(event) => moveCardFocus(event, 'input:enabled')}
              >
                {chapters.map((chapter) => (
                  <BatchCard key={chapter.path} chapter={chapter} busy={!!busy} onSelect={pick} />
                ))}
              </div>
            )}
          </div>
        </section>
        <BatchQueue />
      </div>
    </main>
  )
}
