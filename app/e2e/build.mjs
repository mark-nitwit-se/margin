import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

/** Builds the server and the app, so that the tests never run an old one. It takes a moment if nothing changed. CI has built both already. */
export default function build() {
  if (process.env.MARGIN_E2E_BUILT) return;
  const root = fileURLToPath(new URL('../../', import.meta.url));
  const run = (command, args, cwd) => execFileSync(command, args, { cwd, stdio: ['ignore', 'ignore', 'inherit'] });
  run('cargo', ['build', '--quiet', '--locked', '-p', 'margin-server'], root);
  run('pnpm', ['build', '--logLevel', 'error'], `${root}app`);
}
