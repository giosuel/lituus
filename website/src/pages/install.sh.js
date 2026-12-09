// https://lituus.giosuel.io/install.sh: src/install.sh, with the latest release's version filled
// in at build time (the website is built again after each release, see docs.yml).
import script from '../install.sh?raw';
import { latestVersion } from '../../site.config.mjs';

export function GET() {
  return new Response(script.replaceAll('@VERSION@', latestVersion()), {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
  });
}
