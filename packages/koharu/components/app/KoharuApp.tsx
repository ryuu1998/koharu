'use client'

import { useEffect } from 'react'

import { TitleBar } from '@/components/app/TitleBar'
import { BatchPage } from '@/components/batch/BatchPage'
import { Editor } from '@/components/editor/Editor'
import { SettingsPage } from '@/components/preferences/SettingsPage'
import { StartView } from '@/components/start/StartView'
import { useProject } from '@/lib/queries'
import { useKoharuStore } from '@/lib/store'
import { cn } from '@koharu/ui/lib/utils'

export function KoharuApp() {
  const project = useProject().data
  const selectedPages = useKoharuStore((state) => state.selectedPages)
  const selectPages = useKoharuStore((state) => state.selectPages)
  const selectLayers = useKoharuStore((state) => state.selectLayers)
  const settingsOpen = useKoharuStore((state) => state.settingsOpen)
  const batchOpen = useKoharuStore((state) => state.batchOpen)
  const activePage = project?.page
  const editorOpen = project && !settingsOpen && !batchOpen

  useEffect(() => {
    if (selectedPages.length > 0) return
    selectPages(activePage ? [activePage] : [])
    selectLayers([])
  }, [activePage, selectLayers, selectPages, selectedPages.length])

  return (
    <div
      className={cn(
        'relative flex h-screen w-screen flex-col overflow-hidden text-foreground',
        editorOpen ? 'bg-transparent' : 'bg-[var(--surface-titlebar)]',
      )}
    >
      <TitleBar />
      {settingsOpen ? (
        <SettingsPage />
      ) : batchOpen ? (
        <BatchPage />
      ) : project ? (
        <Editor />
      ) : (
        <StartView />
      )}
    </div>
  )
}
