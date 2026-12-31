'use client'

import { useTranslation } from 'react-i18next'

import { useBatchStore } from '@/lib/batch'
import { pipelineStages } from '@/lib/store'
import { Progress } from '@koharu/ui/components/progress'

export function BatchStageProgress({ path }: { path: string | undefined }) {
  const { t } = useTranslation()
  const activePath = useBatchStore((s) => s.activePath)
  const running = useBatchStore((s) => s.running)
  const stages = useBatchStore((s) => s.stages)
  const activity = useBatchStore((s) => s.stageActivity)
  const paused = useBatchStore((s) => s.pauseState === 'paused')
  const rendering = useBatchStore((s) => s.rendering)
  const progress = useBatchStore((s) => s.progress)
  const source = useBatchStore((s) => s.source)
  const translateLast = useBatchStore((s) => s.translateLast)
  if (!running || !path) return null
  const current = activePath === path
  const total =
    (current ? progress?.total_pages : undefined) ??
    source?.chapters.find((c) => c.path === path)?.pages ??
    0

  return (
    <div
      className='flex shrink-0 flex-col gap-2.5 border-t border-border/70 px-4 py-4'
      aria-label={t('batch.stageProgress')}
    >
      {([...pipelineStages, 'rendering'] as const).map((stage) => {
        const count = current
          ? Math.min(
              total,
              stage === 'rendering' ? (rendering?.completed_pages ?? 0) : (stages[stage] ?? 0),
            )
          : 0
        const name = t(stage === 'rendering' ? 'batch.rendering' : `phase.${stage}`)
        const active = current && !paused && stage !== 'rendering' ? (activity[stage] ?? 0) : 0
        return (
          <div
            key={stage}
            className='grid grid-cols-[minmax(0,1.1fr)_minmax(0,1fr)_auto] items-center gap-x-3 text-xs'
          >
            <span
              className='truncate'
              title={
                stage === 'translate' && !translateLast ? t('batch.cloudContextHint') : undefined
              }
            >
              {name}
            </span>
            <Progress
              value={total ? (count / total) * 100 : 0}
              aria-label={name}
              aria-valuetext={t('batch.pageProgress', { count, total })}
              className='[&_[data-slot=progress-track]]:h-1.5'
            />
            <span className='min-w-12 text-end text-muted-foreground tabular-nums'>
              {count}/{total}
            </span>
            {active > 0 && (
              <span className='col-span-3 text-[11px] text-primary' role='status'>
                {t('batch.activePages', { count: active })}
              </span>
            )}
          </div>
        )
      })}
    </div>
  )
}
