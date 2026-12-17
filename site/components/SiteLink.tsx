import Link from 'next/link'
import type { ComponentProps } from 'react'

export function SiteLink(props: ComponentProps<'a'> & { href: string }) {
  return <Link {...props} prefetch={false} />
}
