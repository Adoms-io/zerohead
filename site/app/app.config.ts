// Nuxt UI's look for the one part the site uses (the search box): flat, no shadow, tokens only.
export default defineAppConfig({
  ui: {
    modal: {
      variants: {
        overlay: { true: { overlay: 'bg-(--overlay)' } },
        fullscreen: { false: { content: 'rounded-(--rounded-input) shadow-none ring-(--line)' } }
      }
    }
  }
})
