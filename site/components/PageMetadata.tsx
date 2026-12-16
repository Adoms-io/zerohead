import { content } from '../lib/content/load'
import { imageAlt } from '../lib/seo'

export function SocialMetadata({ path, title, description }: {
  path: string
  title: string
  description: string
}) {
  const { siteUrl } = content()
  return <>
    <meta property="og:site_name" content="zerohead" />
    <meta property="og:type" content="website" />
    <meta property="og:url" content={siteUrl + path} />
    <meta property="og:title" content={title} />
    <meta property="og:description" content={description} />
    <meta property="og:image" content={siteUrl + '/og.png'} />
    <meta property="og:image:width" content="1200" />
    <meta property="og:image:height" content="630" />
    <meta property="og:image:alt" content={imageAlt} />
    <meta name="twitter:card" content="summary_large_image" />
  </>
}

export function JsonLd({ value }: { value: unknown }) {
  return <script type="application/ld+json" dangerouslySetInnerHTML={{
    __html: JSON.stringify(value).replace(/</g, '\\u003c'),
  }} />
}
