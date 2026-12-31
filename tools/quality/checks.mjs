// One inventory for the local runner and CI. Installation is a separate step.
const npm = (directory, ...args) => ({ executable: 'npm', args: ['--prefix', directory, ...args] });
const cargo = (...args) => ({ executable: 'cargo', args, windows: true });
const ps = script => ({ executable: 'powershell', args: ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', script], windows: true });
// The VM lifecycle harness has no VM-free other coverage; run its host guards
// with the release tooling whenever release-area files change. The harness runs
// under Windows PowerShell 5.1, so name powershell.exe: 'powershell' may become pwsh.
const lifecycle = ['process', 'guards', 'recording', 'unattended-guards'].map(name => ({ ...ps(`tests/acceptance/m08-lifecycle-${name}.ps1`), executable: 'powershell.exe' }));
export const checks = {
  docs: [{ executable: 'node', args: ['tools/docs/validate.mjs'] }],
  site: [{ executable: 'node', args: ['site/generate-social.mjs', '--check', '--check-changed'] }, { executable: 'node', args: ['site/check-guides.mjs'] }, { executable: 'node', args: ['site/generate-csp.mjs', '--check'] }, { executable: 'node', args: ['--test', 'site/generate-csp.test.mjs', 'site/guide-recordings.test.mjs', 'tools/site/tool-guide-guards.test.mjs'] }],
  policy: [{ executable: 'node', args: ['--test', 'tools/quality/policy.test.mjs', 'tools/quality/verify.test.mjs', 'tools/quality/summary.test.mjs', 'tools/quality/coverage.test.mjs', 'tools/quality/coverage-floor.test.mjs', 'tools/quality/quality-history-chart.test.mjs', 'tools/quality/test-trend.test.mjs', 'tools/quality/app-soak-analysis.test.mjs', 'tools/quality/webview-health.test.mjs', 'tools/quality/packaged-shell-windows.test.mjs', 'tools/quality/packaged-shell-timing.test.mjs', 'tools/metrics/code-size.test.mjs'] }],
  'rust-format': [{ executable: 'cargo', args: ['fmt', '--all', '--', '--check'] }, { executable: 'cargo', args: ['fmt', '--manifest-path', 'src-tauri/Cargo.toml', '--', '--check'] }],
  // custom-protocol embeds frontendDist, so build current assets before shell lint.
  'rust-clippy': [{ ...npm('ui', 'run', 'build'), windows: true }, cargo('clippy', '--workspace', '--all-targets', '--all-features', '--locked', '--', '-D', 'warnings'), cargo('clippy', '--manifest-path', 'src-tauri/Cargo.toml', '--all-targets', '--all-features', '--locked', '--', '-D', 'warnings')],
  // The plugin worker's fixture modes (real worker process, pipeline depth, side-chain,
  // default-timer silence) only exist with `test-fixtures`; the workspace run does not turn
  // it on, so a second run covers them. Review finding 2026-12-27: CI never ran them.
  'rust-tests': [cargo('test', '--workspace', '--locked'), cargo('test', '-p', 'audiorouter-plugin-host', '--features', 'test-fixtures', '--locked')],
  'shell-tests': [cargo('test', '--manifest-path', 'src-tauri/Cargo.toml', '--locked')],
  'contract-type': [npm('contracts', 'run', 'typecheck')],
  'contract-drift': [{ ...npm('contracts', 'run', 'check:drift'), windows: true }],
  'ui-format': [npm('ui', 'run', 'format:check')],
  'ui-lint': [npm('ui', 'run', 'lint')],
  'ui-type': [npm('ui', 'run', 'typecheck:all')],
  // Every catalog key, plural form and placeholder, and the generated key and
  // tray-text files. Comparing ui_language.rs needs rustfmt.
  'ui-i18n': [npm('ui', 'run', 'i18n:check')],
  'ui-tests': [npm('ui', 'test')],
  'ui-build': [npm('ui', 'run', 'build')],
  browser: [process.env.BROWSER_SHARD
    ? { executable: 'node', args: ['tools/quality/browser-ci.mjs', 'run'], windows: true }
    : { ...npm('ui', 'run', 'e2e:ci'), windows: true }],
  'streamdeck-type': [npm('tools/streamdeck', 'run', 'typecheck')],
  'streamdeck-tests': [npm('tools/streamdeck', 'test')],
  'streamdeck-build': [npm('tools/streamdeck', 'run', 'build')],
  'probe-build': [cargo('check', '--manifest-path', 'tools/m00-wasapi-probe/Cargo.toml', '--locked'), ps('tests/acceptance/m00-native-build.ps1')],
  'cli-parity': [{ ...ps('tests/acceptance/m01-cli.ps1'), args: [...ps('tests/acceptance/m01-cli.ps1').args, '-AllowNoAudioEndpoints'] }],
  'sdk-provenance': [ps('tests/acceptance/m06-sdk-installer.ps1')],
  'release-tests': ['prepare-artifacts', 'verify-artifacts', 'runbook-command', 'app-only-release'].map(name => ps(`tools/release/test-${name}.ps1`)).concat(lifecycle, [{ executable: 'node', args: ['--test', 'tools/test-ui-hooks.mjs', 'tools/quality/packaged-shell-accessibility.test.mjs'], windows: true }]),
  'release-build': [{ ...ps('tests/acceptance/m08-release.ps1'), args: [...ps('tests/acceptance/m08-release.ps1').args, '-AppOnly'] }],
  'cargo-deny': [{ ...cargo('deny', '--manifest-path', 'Cargo.toml', 'check', 'advisories', 'licenses', 'sources', 'bans'), windows: false }, { ...cargo('deny', '--manifest-path', 'src-tauri/Cargo.toml', 'check', 'advisories', 'licenses', 'sources', 'bans'), windows: false }],
  'npm-audit': ['ui', 'contracts', 'tools/streamdeck'].map(dir => npm(dir, 'audit', '--omit=dev', '--audit-level=high')),
};
export const fast = ['docs', 'policy', 'rust-format', 'contract-type', 'ui-format', 'ui-lint', 'ui-type', 'streamdeck-type'];
export function fullChecks(flags) {
  return [...new Set(['policy',
    ...(flags.docs ? ['docs'] : []), ...(flags.site ? ['site'] : []),
    ...(flags.backend ? ['rust-format', 'rust-clippy', 'rust-tests', 'shell-tests', 'cli-parity'] : []),
    ...(flags.backend || flags.contracts ? ['contract-type', 'contract-drift'] : []),
    ...(flags.ui ? ['ui-format', 'ui-lint', 'ui-i18n', 'ui-tests', 'ui-build'] : []),
    ...(flags.backend || flags.ui ? ['browser'] : []),
    ...(flags.streamdeck ? ['streamdeck-type', 'streamdeck-tests', 'streamdeck-build'] : []),
    ...(flags.probe ? ['probe-build'] : []), ...(flags.sdk ? ['sdk-provenance'] : []),
    ...(flags.release ? ['release-tests', 'release-build'] : []), ...(flags.supply ? ['cargo-deny', 'npm-audit'] : []),
  ])];
}
