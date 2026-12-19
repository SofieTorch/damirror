import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';

const siteUrl = process.env.SITE_URL || 'https://sofietorch.github.io';
const basePath = process.env.BASE_PATH || '';
const isDevPreview = process.env.DOCS_CHANNEL === 'dev' || basePath.endsWith('/dev');

export default defineConfig({
  site: siteUrl,
  base: basePath || '/',
  integrations: [
    starlight({
      title: isDevPreview ? 'damirror · dev' : 'damirror',
      description:
        'A modular, GPU-rendered text and rich-document editor component in pure Rust for stock GPUI.',
      customCss: ['./src/styles/custom.css'],
      social: [
        {
          icon: 'github',
          label: 'GitHub',
          href: 'https://github.com/SofieTorch/damirror',
        },
        {
          icon: 'document',
          label: 'Rust API Docs',
          href: `${basePath}/api/damirror/index.html`,
        },
      ],
      sidebar: [
        {
          label: 'Getting Started',
          items: [
            { label: 'Installation', slug: 'getting-started/installation' },
            { label: 'Quick Start', slug: 'getting-started/quick-start' },
          ],
        },
        {
          label: 'Core Concepts',
          items: [
            { label: 'Architecture & Rendering', slug: 'concepts/architecture' },
            { label: 'State, Facets & Compartments', slug: 'concepts/state-and-extensions' },
            { label: 'Decorations, Widgets & Overlays', slug: 'concepts/decorations-and-widgets' },
          ],
        },
        {
          label: 'Plugin Tutorials',
          items: [
            { label: '1. Custom Keybindings & Commands', slug: 'tutorials/custom-keybindings' },
            { label: '2. Live Preview & Mixed Font Sizes', slug: 'tutorials/live-preview' },
            { label: '3. Interactive GPUI Widgets', slug: 'tutorials/interactive-widgets' },
            { label: '4. Autocomplete & Search', slug: 'tutorials/autocomplete-and-search' },
            { label: '5. Syntax Highlighting & Folding', slug: 'tutorials/syntax-and-folding' },
            { label: '6. Diagnostics & Quick Fixes', slug: 'tutorials/diagnostics-and-linting' },
            { label: '7. Tree-sitter Languages', slug: 'tutorials/tree-sitter' },
          ],
        },
        {
          label: 'Official Plugins',
          items: [
            { label: 'Plugin Crates Reference', slug: 'plugins/overview' },
          ],
        },
      ],
    }),
  ],
});
