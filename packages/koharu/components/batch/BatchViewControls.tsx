'use client'

import {
  ArrowDown,
  ArrowUp,
  ChevronDown,
  GalleryVerticalEnd,
  Image,
  PanelBottom,
} from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { type BatchSort, CARD_SIZES, sortBatchChapters, useBatchStore } from '@/lib/batch'
import { Button } from '@koharu/ui/components/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@koharu/ui/components/dropdown-menu'
import { Slider } from '@koharu/ui/components/slider'

export function BatchSelectAll({ busy }: { busy: boolean }) {
  const { t } = useTranslation()
  const source = useBatchStore((s) => s.source)
  const selected = useBatchStore((s) => s.selected)
  const exported = useBatchStore((s) => s.exported)
  const running = useBatchStore((s) => s.running)
  const pending = source?.chapters.filter((c) => !c.error && !exported[c.path]) ?? []
  const allSelected = pending.length > 0 && pending.every((c) => selected.includes(c.path))
  return (
    <Button
      variant='outline'
      disabled={busy || !pending.length || (running && allSelected)}
      onClick={() => {
        const state = useBatchStore.getState()
        void state
          .select(
            allSelected
              ? []
              : [
                  ...selected,
                  ...sortBatchChapters(pending, state.sortBy, state.sortDescending, state)
                    .filter((c) => !selected.includes(c.path))
                    .map((c) => c.path),
                ],
          )
          .catch(() => undefined)
      }}
    >
      {t(running ? 'batch.addRemaining' : allSelected ? 'batch.deselectAll' : 'batch.selectAll')}
    </Button>
  )
}

export function BatchViewControls() {
  const { t } = useTranslation()
  const cardSize = useBatchStore((s) => s.cardSize)
  const cardLayout = useBatchStore((s) => s.cardLayout)
  const toggleCardLayout = useBatchStore((s) => s.toggleCardLayout)
  const sortBy = useBatchStore((s) => s.sortBy)
  const descending = useBatchStore((s) => s.sortDescending)
  const setCardSize = useBatchStore((s) => s.setCardSize)
  const setSort = useBatchStore((s) => s.setSort)
  const Direction = descending ? ArrowDown : ArrowUp
  const direction = t(`batch.sort.${sortBy}.${descending ? 'descending' : 'ascending'}`)
  const layout = t(cardLayout === 'overlay' ? 'batch.layout.caption' : 'batch.layout.overlay')

  return (
    <>
      <div className='flex shrink-0 items-center' role='group' aria-label={t('batch.sort.label')}>
        <Button
          variant='ghost'
          className='gap-1.5 rounded-e-none pe-1.5'
          aria-label={t('batch.sort.reverse', { direction })}
          title={direction}
          onClick={() => setSort(sortBy)}
        >
          {t(`batch.sort.${sortBy}.label`)}
          <Direction className='size-4' aria-hidden='true' />
        </Button>
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button
                variant='ghost'
                size='icon'
                className='w-7 rounded-s-none'
                aria-label={t('batch.sort.choose')}
              />
            }
          >
            <ChevronDown className='size-4' />
          </DropdownMenuTrigger>
          <DropdownMenuContent align='end' className='w-52'>
            {(['added', 'size', 'pages', 'status'] as const).map((field: BatchSort) => (
              <DropdownMenuItem
                key={field}
                className='justify-between text-[13px]'
                onClick={() => setSort(field)}
                title={field === 'added' ? t('batch.sort.addedHint') : undefined}
              >
                {t(`batch.sort.${field}.label`)}
                {field === sortBy && <Direction className='size-4' aria-label={direction} />}
              </DropdownMenuItem>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
      <Button
        variant='ghost'
        size='icon'
        onClick={toggleCardLayout}
        aria-label={layout}
        title={layout}
      >
        {cardLayout === 'overlay' ? <PanelBottom /> : <GalleryVerticalEnd />}
      </Button>
      <div
        className='flex shrink-0 items-center gap-2 text-muted-foreground'
        role='group'
        aria-label={t('batch.cardSize')}
        title={t('batch.cardSize')}
      >
        <Image className='size-[13px]' aria-hidden='true' />
        <Slider
          aria-label={t('batch.cardSize')}
          {...CARD_SIZES}
          value={cardSize}
          onValueChange={setCardSize}
          className='shrink-0'
          style={{ width: 120 }}
        />
        <Image className='size-5' aria-hidden='true' />
      </div>
    </>
  )
}
