import { z } from 'zod'

const text = z.string().min(1)
const link = z.object({ label: text, to: text })
const chapterIds = ['teams', 'guardrails', 'local', 'integrations'] as const
const chapter = z.object({
  id: z.enum(chapterIds),
  headline: text,
  copy: text,
  links: z.array(link),
})

export const homeSchema = z.object({
  title: text,
  headline: text,
  lede: text,
  primary: link,
  secondary: link,
  explore: link,
  installGuide: link,
  stageCaption: text,
  chapters: z.array(chapter).refine(
    chapters => chapters.map(chapter => chapter.id).join() === chapterIds.join(),
    'Expected teams, guardrails, local and integrations in order',
  ),
  faq: z.object({
    title: text,
    items: z.array(z.object({ question: text, answer: text })),
    licenseQuestion: text,
  }),
  momentum: z.object({ summary: text, useCases: z.array(link), comparisons: z.array(link) }),
  closing: z.object({ headline: text, subcopy: text, primary: link, secondary: link }),
})

const system = z.enum(['linux', 'macos', 'windows'])
const command = z.object({
  label: z.string(),
  code: text,
  note: text.optional(),
  systems: z.array(system).optional(),
})

export const installSchema = z.object({
  status: text,
  start: z.object({
    title: text,
    code: text.optional(),
    commands: z.array(command).min(1).optional(),
    others: text.optional(),
    scripts: z.array(z.object({ label: text, href: z.enum(['/install.sh', '/install.ps1']) })).optional(),
    requires: text.optional(),
    text,
    note: text.optional(),
    link,
  }).refine(start => !(start.code && start.commands), 'Use code or commands'),
})

export const sourceSchema = z.object({
  description: text,
  status: z.object({ lead: text, text }),
  trustSource: text,
  faqLicense: text,
  docsNotice: text.optional(),
  clone: text.optional(),
})

export const switchesSchema = z.strictObject({
  ready: z.boolean(),
  macos_windows: z.boolean(),
}).refine(flags => flags.ready || !flags.macos_windows, 'macos_windows: true needs ready: true')

export const markdownSchema = z.object({
  title: text,
  description: text,
  path: text.optional(),
  seo: z.object({ title: text.optional() }).optional(),
})

export const groupSchema = z.object({ title: text })

export function validate<T>(schema: z.ZodType<T>, input: unknown, file: string): T {
  const result = schema.safeParse(input)
  if (result.success) return result.data
  throw new Error(result.error.issues.map(issue =>
    `${file}${issue.path.length ? ':' + issue.path.join('.') : ''}: ${issue.message}`,
  ).join('\n'))
}

export type Install = z.infer<typeof installSchema>
export type InstallCommand = z.infer<typeof command>
export type InstallSystem = z.infer<typeof system>
export type ChapterId = typeof chapterIds[number]
