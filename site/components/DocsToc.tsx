'use client'

import { useEffect, useState } from 'react'
import type { Heading } from '../lib/content/markdown'

export function DocsToc({ headings }: { headings: Heading[] }) {
  const [active, setActive] = useState('')
  useEffect(() => {
    const observer = new IntersectionObserver(entries => {
      const first = entries.find(entry => entry.isIntersecting)
      if (first) setActive(first.target.id)
    }, { rootMargin: '0px 0px -70% 0px' })
    for (const { id } of headings) {
      const heading = document.getElementById(id)
      if (heading) observer.observe(heading)
    }
    return () => observer.disconnect()
  }, [headings])

  return headings.length > 0 && <nav className="toc" aria-label="On this page">
    <p>On this page</p>
    {headings.map(({ id, text }) => <a key={id} href={'#' + id}
      aria-current={active === id ? 'true' : undefined}>{text}</a>)}
  </nav>
}
