// Lituus website (Astro + Starlight). See README.md in this directory.
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import { remarkBaseLinks } from './plugins/remark-base-links.mjs';
import { BASE, SITE } from './site.config.mjs';

export default defineConfig({
  // Set in site.config.mjs (the only place that knows the base path).
  site: SITE,
  base: BASE,
  markdown: {
    remarkPlugins: [remarkBaseLinks(BASE)],
  },
  integrations: [
    starlight({
      title: 'Lituus',
      description:
        'A settings app for Hyprland and other desktops that don’t have one, written in Rust. Network, Bluetooth, displays, sound, input, wallpaper, apps and more.',
      logo: { src: './src/assets/mark.svg' },
      favicon: '/favicon.svg',
      customCss: ['./src/styles/custom.css'],
      components: {
        ThemeProvider: './src/components/ThemeProvider.astro',
        ThemeSelect: './src/components/ThemeSelect.astro',
      },
      social: [{ icon: 'github', label: 'GitHub', href: 'https://github.com/giosuel/lituus' }],
      editLink: {
        baseUrl: 'https://github.com/giosuel/lituus/edit/main/website/',
      },
      lastUpdated: false,
      sidebar: [
        {
          label: 'Getting started',
          items: ['introduction', 'quick-start', 'install', 'guide/hyprland'],
        },
        {
          label: 'User manual',
          // The pages in the app's order: the window, then its sidebar's pages as it lists them.
          items: [
            'guide/window',
            'guide/network',
            'guide/bluetooth',
            'guide/displays',
            'guide/sound',
            'guide/input',
            'guide/power',
            'guide/printers',
            'guide/appearance',
            'guide/wallpaper',
            'guide/night-light',
            'guide/apps',
            'guide/default-apps',
            'guide/system',
            'guide/date-language',
            'guide/accessibility',
            'guide/settings',
          ],
        },
        { label: 'Development', link: '/development/' },
      ],
    }),
  ],
});
