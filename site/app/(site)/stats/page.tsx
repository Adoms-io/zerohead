import { DownloadStats } from '../../../components/DownloadStats'
import { JsonLd, SocialMetadata } from '../../../components/PageMetadata'
import { metadataFor, pageGraph, statsDescription } from '../../../lib/seo'

export function generateMetadata() {
  return metadataFor('/stats', 'Downloads · zerohead', statsDescription)
}

export default function Stats() {
  return <>
    <SocialMetadata path="/stats" title="Downloads · zerohead" description={statsDescription} />
    <JsonLd value={pageGraph('/stats', 'Downloads', statsDescription)} />
    <main id="main" className="inner article stats-page">
      <h1>Downloads</h1>
      <p className="lede">
        Aggregate release archive downloads served by <code>zerohead.app/download</code>. No cookies, no IP addresses, and no telemetry from zerohead itself.
      </p>
      <DownloadStats />
    </main>
  </>
}
