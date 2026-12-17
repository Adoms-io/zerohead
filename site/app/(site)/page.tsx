import { ArrowDown, ArrowRight, ArrowUpRight, ChevronDown } from 'lucide-react'
import { Fragment } from 'react'
import { HomeChapterDemo } from '../../components/HomeChapterDemo'
import { HomeWorkspaceStage } from '../../components/HomeWorkspaceStage'
import { InstallCommands } from '../../components/InstallCommands'
import { JsonLd, SocialMetadata } from '../../components/PageMetadata'
import { SiteLink } from '../../components/SiteLink'
import { content } from '../../lib/content/load'
import { faqItems, homeGraph, metadataFor } from '../../lib/seo'

const adapters = [
  ['Claude Code', 'claude-code'], ['Codex', 'codex'], ['Antigravity', 'antigravity'],
  ['OpenCode', 'opencode'], ['Cursor', 'cursor'], ['Pi', 'pi'],
]

export function generateMetadata() {
  const { home, source } = content()
  return metadataFor('/', home.title, source.description)
}

export default function Home() {
  const { home, install, installer, source, version, repoUrl } = content()
  const { start } = install
  return <>
    <SocialMetadata path="/" title={home.title} description={source.description} />
    <JsonLd value={homeGraph()} />
    <main id="main">
      <section className="hero">
        <div className="inner">
          <SiteLink className="edition" href="/changelog">{repoUrl ? 'Open source' : 'zerohead'} · v{version}</SiteLink>
          <h1>{home.headline}</h1>
          <p className="lede">{home.lede}</p>
          <div className="acts">
            <SiteLink className="btn main" href={home.primary.to}>
              {installer.ready ? home.installGuide.label : home.primary.label}
              <ArrowUpRight className="i" aria-hidden="true" />
            </SiteLink>{' '}
            <a className="hero-action-link" href={home.explore.to}>
              {home.explore.label} <ArrowDown className="i" aria-hidden="true" />
            </a>
          </div>
          {!installer.ready && <p className="status"><b>{source.status.lead}</b> {source.status.text} {install.status}</p>}
        </div>
      </section>
      <nav className="platforms" aria-label="Supported agents">
        <div className="inner">
          <span>Works with</span>
          {adapters.map(([name, slug]) => <SiteLink key={slug} href={`/docs/agents/${slug}`}>{name}</SiteLink>)}
        </div>
      </nav>
      <div className="inner">
        <section id="stage" className="stage-section" aria-label="Interactive Fieldnotes workspace">
          <h2>Where you come in</h2>
          <HomeWorkspaceStage />
          <p className="stage-caption">{home.stageCaption}</p>
        </section>
        {home.chapters.map((chapter, index) => <section key={chapter.id} id={chapter.id}
          className={index % 2 === 1 ? 'chapter chapter-flip' : 'chapter'}>
          <div className="chapter-copy">
            <h2>{chapter.headline}</h2>
            <p className="chapter-text">{chapter.copy}</p>
            <p className="chapter-links">
              {chapter.links.map(link => <SiteLink key={link.to} className="prose-link" href={link.to}>{link.label}</SiteLink>)}
            </p>
          </div>
          <div className="chapter-visual"><HomeChapterDemo chapterId={chapter.id} /></div>
        </section>)}
        <section id="faq" className="faq-section">
          <h2>{home.faq.title}</h2>
          <div className="faq-list">
            {faqItems().map(item => <details key={item.question} className="faq-item">
              <summary><span>{item.question}</span><ChevronDown className="i faq-chevron" aria-hidden="true" /></summary>
              <p className="faq-answer">{item.answer}</p>
            </details>)}
          </div>
        </section>
        <section className="momentum-section" aria-label="Recent releases and guides">
          <p className="momentum-lead">Actively shipped — <b>v{version}</b> {home.momentum.summary}</p>
          <div className="momentum-rails">
            <p className="momentum-rail">
              <SiteLink className="prose-link" href="/changelog">Changelog (v{version})</SiteLink>
              {home.momentum.useCases.map(item => <Fragment key={item.to}>
                {' · '}<SiteLink className="prose-link" href={item.to}>{item.label}</SiteLink>
              </Fragment>)}
            </p>
            <p className="momentum-rail">
              {home.momentum.comparisons.map((item, index) => <Fragment key={item.to}>
                {index > 0 && ' · '}<SiteLink className="prose-link" href={item.to}>{item.label}</SiteLink>
              </Fragment>)}
            </p>
          </div>
        </section>
        <section className="closing-section">
          <h2>{home.closing.headline}</h2>
          <p className="closing-sub">{home.closing.subcopy}</p>
          {installer.ready ? <>
            <InstallCommands start={start} trustSource={source.trustSource} repoUrl={repoUrl} />
            <div className="acts closing-acts">
              <SiteLink className="btn main" href={home.closing.primary.to}>
                {home.closing.primary.label}<ArrowRight className="i" aria-hidden="true" />
              </SiteLink>
              <SiteLink className="btn" href={home.closing.secondary.to}>{home.closing.secondary.label}</SiteLink>
            </div>
          </> : <>
            <p className="more">{start.text} <SiteLink href={start.link.to}>{start.link.label}</SiteLink></p>
            {start.note && <p className="more">{start.note}</p>}
          </>}
        </section>
      </div>
    </main>
  </>
}
