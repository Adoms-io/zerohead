'use client'

import { revealAppearance } from '@zerohead/design/appearance'
import { Moon, Mountain, Sun } from 'lucide-react'
import type { MouseEvent } from 'react'

function toggle(event: MouseEvent<HTMLButtonElement>, key: 'design' | 'theme') {
  const root = document.documentElement
  const next = key === 'design'
    ? (root.dataset.design === 'alpine' ? 'classic' : 'alpine')
    : (getComputedStyle(root).colorScheme === 'light' ? 'dark' : 'light')

  revealAppearance(event.currentTarget, () => {
    if (next === 'classic') delete root.dataset.design
    else root.dataset[key] = next
    try {
      if (next === 'classic') localStorage.removeItem('zerohead.design')
      else localStorage.setItem('zerohead.' + key, next)
    } catch {
      // The selection still applies to this page when storage is blocked.
    }
  })
}

export function SiteAppearance() {
  return <>
    <button type="button" className="appearance-toggle" title="Switch design" onClick={event => toggle(event, 'design')}>
      <Mountain className="i landscape" aria-hidden="true" />
      <span className="sr-only">Switch to </span><span className="to-alpine">Alpine</span><span className="to-classic">Classic</span>
    </button>
    <button type="button" className="appearance-toggle" title="Toggle light and dark" onClick={event => toggle(event, 'theme')}>
      <span className="to-light"><Sun className="i" aria-hidden="true" /><span className="sr-only">Use light theme</span></span>
      <span className="to-dark"><Moon className="i" aria-hidden="true" /><span className="sr-only">Use dark theme</span></span>
    </button>
  </>
}
