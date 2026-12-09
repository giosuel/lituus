// Where the site is published. This is the ONLY place that knows the base path. Content links are
// root-relative ("/guide/hyprland/"), and plugins/remark-base-links.mjs prefixes BASE at build
// time. Served at the root of its own domain, so BASE is '/'.
import { execFileSync } from 'node:child_process';

export const SITE = 'https://lituus.giosuel.io';
export const BASE = '/';

let latest;

/**
 * The latest release's version without its "v" (e.g. "0.6.0"), for the install commands. CI sets
 * LITUUS_VERSION from GitHub's latest release, so the commands only name packages that are up;
 * the website is built again once a release is published (docs.yml). Without it, the newest
 * stable tag in this checkout.
 */
export function latestVersion() {
  if (latest) return latest;
  let tag = process.env.LITUUS_VERSION;
  if (!tag) {
    const tags = execFileSync('git', ['tag', '--list', 'v[0-9]*', '--sort=-v:refname'], {
      encoding: 'utf8',
    });
    tag = tags.split('\n').find((t) => /^v\d+\.\d+\.\d+$/.test(t));
  }
  if (!tag || !/^v?\d+\.\d+\.\d+$/.test(tag)) {
    throw new Error(`No release version for the install commands (LITUUS_VERSION=${tag ?? ''})`);
  }
  latest = tag.replace(/^v/, '');
  return latest;
}
