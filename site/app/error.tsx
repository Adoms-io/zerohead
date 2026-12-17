'use client'

import { NotFound } from '../components/NotFound'

export default function ErrorPage() {
  return <><title>Something went wrong · zerohead</title><NotFound lost={false} /></>
}
