import type { ReactNode } from 'react'
import { CopyButton } from './CopyButton'

export function ProsePre({ children, code }: { children?: ReactNode; code: string }) {
  return <div className="code-block">
    <pre>{children}</pre>
    <CopyButton code={code} />
  </div>
}
