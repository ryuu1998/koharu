'use client'

import { Dialog } from '@base-ui/react/dialog'
import { Minus, Plus, RotateCcw, X } from 'lucide-react'
import type { RefObject } from 'react'
import { useTranslation } from 'react-i18next'

import { updateReaderSettings, useReaderStore } from '@/lib/reader'
import type { ReaderSettings } from '@koharu/ipc/protocol'
import { Button } from '@koharu/ui/components/button'
import { Kbd } from '@koharu/ui/components/kbd'

const shortcuts = [
  ['turn', ['←', '→']],
  ['advance', ['Space', '↓']],
  ['ends', ['Home', 'End']],
  ['zoom', ['+', '−', '0']],
  ['layout', ['1', '2', '3']],
  ['chapter', ['P', 'N']],
  ['fullscreen', ['F']],
  ['controls', ['M']],
  ['back', ['Esc']],
] as const
const mouse = ['click', 'wheel', 'zoomWheel', 'doubleClick', 'drag'] as const

type ChoiceGroup = 'layout' | 'direction' | 'fit'
type ChoiceLabel = { [K in ChoiceGroup]: `library.${K}.${ReaderSettings[K]}` }[ChoiceGroup]

export function ReaderSettingsPanel({
  open,
  onOpenChange,
  container,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  container: RefObject<HTMLDivElement | null>
}) {
  const { t } = useTranslation()
  const settings = useReaderStore((state) => state.settings)
  const choices = <K extends ChoiceGroup>(key: K, options: ReaderSettings[K][]) => (
    <div className='reader-option-group'>
      {options.map((value) => (
        <button
          key={value}
          type='button'
          aria-pressed={settings[key] === value}
          onClick={() => void updateReaderSettings({ [key]: value })}
        >
          {t(`library.${key}.${value}` as ChoiceLabel)}
        </button>
      ))}
    </div>
  )
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange} modal={false}>
      <Dialog.Portal container={container}>
        <Dialog.Popup
          className='reader-settings-sheet'
          finalFocus={() => document.querySelector<HTMLElement>('[data-reader-settings-trigger]')}
        >
          <div className='reader-settings-header'>
            <Dialog.Title>{t('library.settings')}</Dialog.Title>
            <Dialog.Close
              render={
                <Button variant='ghost' size='icon-sm' aria-label={t('library.closeSettings')} />
              }
            >
              <X />
            </Dialog.Close>
          </div>
          <div className='reader-settings-body'>
            <section>
              <h3>{t('library.pageLayout')}</h3>
              {choices('layout', ['single', 'spread', 'webtoon'])}
            </section>
            <section>
              <h3>{t('library.readingDirection')}</h3>
              {choices('direction', ['rtl', 'ltr'])}
            </section>
            <section>
              <h3>{t('library.pageFit')}</h3>
              {choices(
                'fit',
                settings.layout === 'webtoon' ? ['width'] : ['page', 'width', 'height', 'original'],
              )}
              {settings.layout === 'webtoon' && (
                <p className='reader-setting-note'>{t('library.webtoonFit')}</p>
              )}
            </section>
            <section>
              <h3>{t('library.zoom')}</h3>
              <div className='reader-zoom-row'>
                <Button
                  variant='outline'
                  size='icon-sm'
                  aria-label={t('library.zoomOut')}
                  onClick={() => void updateReaderSettings({ zoom: settings.zoom - 0.1 })}
                >
                  <Minus />
                </Button>
                <output>{Math.round(settings.zoom * 100)}%</output>
                <Button
                  variant='outline'
                  size='icon-sm'
                  aria-label={t('library.zoomIn')}
                  onClick={() => void updateReaderSettings({ zoom: settings.zoom + 0.1 })}
                >
                  <Plus />
                </Button>
                <Button
                  variant='ghost'
                  size='icon-sm'
                  aria-label={t('library.resetZoom')}
                  onClick={() => void updateReaderSettings({ zoom: 1 })}
                >
                  <RotateCcw />
                </Button>
              </div>
            </section>
            <p className='reader-setting-note'>{t('library.globalSettings')}</p>
            <section>
              <h3>{t('library.keyboard')}</h3>
              <dl className='reader-shortcuts'>
                {shortcuts.map(([action, keys]) => (
                  <div key={action}>
                    <dt>{t(`library.keys.${action}`)}</dt>
                    <dd>
                      {keys.map((key) => (
                        <Kbd key={key}>{key}</Kbd>
                      ))}
                    </dd>
                  </div>
                ))}
              </dl>
            </section>
            <section>
              <h3>{t('library.mouse')}</h3>
              <ul className='reader-shortcuts'>
                {mouse.map((action) => (
                  <li key={action}>{t(`library.gestures.${action}`)}</li>
                ))}
              </ul>
            </section>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  )
}
