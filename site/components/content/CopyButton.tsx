'use client'

import { Check, Copy } from 'lucide-react'
import { useClipboard } from '../../hooks/useClipboard'

export function CopyButton({ code }: { code: string }) {
  const { copied, copy } = useClipboard()
  const Icon = copied !== null ? Check : Copy
  return <>
    <button className="copy" type="button" aria-label={copied !== null ? 'Copied' : 'Copy code'}
      onClick={() => void copy(code)}>
      <Icon className="i" aria-hidden="true" />
    </button>
    <span className="sr-only" aria-live="polite">{copied !== null ? 'Copied' : ''}</span>
  </>
}
