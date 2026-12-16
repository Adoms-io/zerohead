import { SiteAppearance } from './SiteAppearance'
import { SiteMark } from './SiteMark'

export function NotFound({ lost }: { lost: boolean }) {
  return <div className="site">
    <header className="bar">
      <div className="inner">
        <a className="brand" href="/"><SiteMark />zerohead</a>
        <div className="bar-end"><SiteAppearance /></div>
      </div>
    </header>
    <main id="main" className="inner lost">
      <h1>{lost ? 'There is no page here.' : 'Something went wrong.'}</h1>
      <p className="lede">{lost ? 'The address may be old, or mistyped.' : 'Try the page again in a moment.'}</p>
      <div className="acts">
        <a className="btn main" href="/docs/get-started/install">Read the docs</a>
        <a className="btn" href="/">Home</a>
      </div>
    </main>
    <footer className="foot">
      <div className="inner">
        <span className="brand">zerohead</span>
        <a href="/">Home</a>
        <a href="/docs/get-started/install">Docs</a>
        <a href="/privacy">Privacy</a>
        <span>MIT license</span>
      </div>
    </footer>
  </div>
}
