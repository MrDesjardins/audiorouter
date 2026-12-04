import test from 'node:test';
import assert from 'node:assert/strict';
import { classifyChanges, expectedJobs, areas } from './policy.mjs';
import { evaluateGate } from './gate.mjs';
import { spawnSync, execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync, readdirSync, unlinkSync, rmdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { checks, fullChecks } from './checks.mjs';
import { packagedShellEnvironment } from './packaged-shell-environment.mjs';
import { backendSpecs } from './browser-scope.mjs';

test('affected areas are exact for assets, workflows, shell and packaging', () => {
  const cases = [
    [['docs/images/route.png', 'docs/data/result.csv', 'docs/image.svg'], ['docs']],
    ...['ci', 'quality', 'pages', 'code-size', 'marketing-metrics', 'dependabot-auto-merge', 'jev-review', 'vst-nightly'].map(name => [[`.github/workflows/${name}.yml`], []]),
    [['tools/vst-qualification/run.ps1'], ['sdk']],
    [['.github/workflows/manual-release.yml'], ['release']],
    [['src-tauri/src/lib.rs'], ['backend']],
    [['src-tauri/tauri.release.conf.json'], ['backend', 'release']],
    [['src-tauri/build.rs'], ['backend', 'release']],
    [['src-tauri/installer-hooks.nsh'], ['backend', 'release']],
    [['src-tauri/http-assets/swagger-ui-bundle.js'], ['backend', 'release']],
    [['ui/package-lock.json'], ['ui', 'release', 'supply']],
    ...['build-desktop', 'test-build-desktop', 'run-vb-cable-desktop', 'stage-mcp-cli'].map(name => [[`tools/${name}.ps1`], ['backend', 'release']]),
    [['.github/workflows/new.yml'], areas],
  ];
  for (const [files, enabled] of cases) {
    const flags = classifyChanges(files);
    assert.deepEqual(areas.filter(area => flags[area]).sort(), [...enabled].sort(), files.join(','));
  }
});

test('backend browser selection follows helpers, cycles and unknown imports', () => {
  const root = mkdtempSync(join(tmpdir(), 'browser-scope-'));
  try {
    const files = {
      'real-backend.ts': '',
      'helper.ts': 'export { test } from "./real-backend";',
      'direct.pw.ts': 'import { test } from "./real-backend";',
      'indirect.pw.ts': 'import { test } from "./helper";',
      'mock.pw.ts': 'import { test } from "@playwright/test";',
      'unknown.pw.ts': 'import { test } from "./missing";',
      'dynamic.pw.ts': 'const test = import("./real-backend");',
      'cycle.ts': 'import "./cycle";',
      'cycle.pw.ts': 'import "./cycle";',
      'nested/backend.pw.ts': 'import { test } from "../real-backend";',
    };
    mkdirSync(join(root, 'nested'));
    for (const [name, source] of Object.entries(files)) writeFileSync(join(root, name), source);
    assert.deepEqual(backendSpecs(root).sort(), ['direct.pw.ts', 'dynamic.pw.ts', 'indirect.pw.ts', 'nested/backend.pw.ts', 'unknown.pw.ts']);
  } finally {
    // This fixture contains only files written above, never node_modules/junctions.
    unlinkSync(join(root, 'nested/backend.pw.ts'));
    rmdirSync(join(root, 'nested'));
    for (const name of readdirSync(root)) unlinkSync(join(root, name));
    rmdirSync(root);
  }
});

test('each new required job fails the gate on skips, cancellation and failure', () => {
  for (const job of ['ui', 'release', 'browser-prepare', 'browser']) {
    for (const result of ['skipped', 'cancelled', 'failure', undefined]) {
      const needs = needsFor(classifyChanges([], { full: true }));
      needs[job] = result ? { result } : undefined;
      assert.ok(evaluateGate(needs).some(error => error.startsWith(`${job}:`)));
    }
  }
});

test('full nightly, four isolated shards, shared fixtures and trusted cache are wired', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/ci.yml', import.meta.url), 'utf8');
  assert.match(workflow, /schedule:\s+- cron: "47 3 \* \* \*"/);
  assert.match(workflow, /shard: \[1, 2, 3, 4\]/);
  assert.match(workflow, /fail-fast: false/);
  assert.match(workflow, /needs: \[changes, browser-prepare\]/);
  assert.match(workflow, /name: browser-fixtures\s+path: target/);
  assert.match(workflow, /target\/debug\/examples\/e2e_backend.exe\s+target\/browser-acceptance-ui/);
  assert.match(workflow, /BROWSER_SCOPE:.*outputs.ui == 'true' && 'all' \|\| 'backend'/);
  assert.match(workflow, /name: Save trusted Rust cache\s+if: github.ref == 'refs\/heads\/main' && github.event_name != 'pull_request'/);
  assert.match(workflow, /name: playwright-results-\$\{\{ matrix.shard \}\}/);
  assert.match(workflow, /name: Validate all workflow syntax and expressions/);
  assert.match(workflow, /sha256sum --check --strict/);
});

const fixtures = [
  ['docs', ['docs/spec/09-interface.md'], ['docs']],
  ['agent instructions', ['AGENTS.md'], ['docs']],
  ['ui', ['ui/src/App.tsx'], ['ui', 'windows']],
  ['backend', ['crates/control/src/service.rs'], ['backend', 'rust', 'windows']],
  ['contracts consumers', ['contracts/src/index.ts'], ['contracts', 'backend', 'ui', 'streamdeck', 'rust']],
  ['streamdeck source', ['tools/streamdeck/src/index.ts'], ['streamdeck']],
  ['streamdeck lock', ['tools/streamdeck/package-lock.json'], ['streamdeck', 'supply']],
  ['ui lock', ['ui/package-lock.json'], ['ui', 'supply']],
  ['root lock', ['Cargo.lock'], ['backend', 'supply']],
  ['shell lock', ['src-tauri/Cargo.lock'], ['backend', 'release', 'supply']],
  ['website guide', ['site/tools/group.html'], ['site']],
  ['website styles', ['site/assets/compare.css'], ['site']],
  ['CI change', ['.github/workflows/ci.yml'], []],
  ['Jev workflow', ['.github/workflows/jev-review.yml'], []],
  ['quality workflow', ['.github/workflows/quality.yml'], []],
  ['policy change', ['tools/quality/policy.mjs'], []],
  ['project size metrics', ['tools/metrics/code-size.mjs'], []],
  ['documentation validator', ['tools/docs/validate.mjs'], ['docs']],
  ['mixed website and backend', ['site/compare.html', 'crates/engine/src/lib.rs'], ['site', 'backend', 'rust', 'windows']],
  ['toolchain', ['rust-toolchain.toml'], areas],
  ['future executable', ['new-runner/config.js'], areas],
];
for (const [name, files, enabled] of fixtures) test(`classifies ${name}`, () => {
  const flags = classifyChanges(files);
  for (const area of enabled) assert.equal(flags[area], true, area);
  if (name === 'docs' || name === 'agent instructions') {
    assert.equal(flags.docs, true);
    for (const [key, value] of Object.entries(flags)) if (key !== 'docs') assert.equal(value, false, key);
  }
  if (name.startsWith('website')) {
    assert.equal(flags.site, true);
    assert.equal(flags.windows, false);
    for (const area of ['backend', 'contracts', 'ui', 'probe', 'sdk', 'release', 'streamdeck', 'supply', 'docs']) assert.equal(flags[area], false, area);
  }
  if (name.startsWith('streamdeck')) { assert.equal(flags.backend, false); assert.equal(flags.ui, false); }
});
test('full manual verification enables all areas', () => { for (const value of Object.values(classifyChanges([], { full: true }))) assert.equal(value, true); });
test('main push classifies the pushed before/after diff', () => {
  const root = mkdtempSync(join(tmpdir(), 'audiorouter-policy-'));
  try {
    execFileSync('git', ['init'], { cwd: root, stdio: 'ignore' });
    execFileSync('git', ['config', 'user.email', 'ci@example.invalid'], { cwd: root });
    execFileSync('git', ['config', 'user.name', 'CI policy test'], { cwd: root });
    writeFileSync(join(root, 'README.md'), 'baseline\n');
    execFileSync('git', ['add', '.'], { cwd: root });
    execFileSync('git', ['commit', '-m', 'baseline'], { cwd: root, stdio: 'ignore' });
    const before = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim();
    mkdirSync(join(root, 'site'), { recursive: true });
    writeFileSync(join(root, 'site', 'compare.html'), '<title>site</title>\n');
    execFileSync('git', ['add', '.'], { cwd: root });
    execFileSync('git', ['commit', '-m', 'site update'], { cwd: root, stdio: 'ignore' });
    const after = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim();
    const eventPath = join(root, 'event.json'), outputPath = join(root, 'github-output.txt');
    writeFileSync(eventPath, JSON.stringify({ before, after }));
    const script = fileURLToPath(new URL('./policy.mjs', import.meta.url));
    const result = spawnSync(process.execPath, [script, '--github', '--event', 'push'], {
      cwd: root, encoding: 'utf8',
      env: { ...process.env, GITHUB_EVENT_PATH: eventPath, GITHUB_OUTPUT: outputPath },
    });
    assert.equal(result.status, 0, result.stderr);
    const flags = JSON.parse(result.stdout);
    const outputs = readFileSync(outputPath, 'utf8');
    const encodedPages = outputs.match(/^site_pages_b64=(.*)$/m)?.[1] ?? '';
    assert.deepEqual(Buffer.from(encodedPages, 'base64').toString('utf8').split('\n'), ['compare.html']);
    assert.equal(flags.docs, false);
    assert.equal(flags.site, true);
    assert.equal(flags.windows, false);
    assert.equal(flags.backend, false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
test('handles backslashes and paths with spaces; rejects path traversal', () => {
  assert.equal(classifyChanges(['ui\\src\\a b.ts']).ui, true);
  assert.throws(() => classifyChanges(['../ui/a.ts']));
  assert.throws(() => classifyChanges(['C:\\ui\\a.ts']));
  assert.throws(() => classifyChanges(['/ui/a.ts']));
});
function needsFor(flags) {
  return { changes: { result: 'success', outputs: Object.fromEntries(Object.entries(flags).map(([key, value]) => [key, String(value)])) },
    ...Object.fromEntries(Object.entries(expectedJobs(flags)).map(([job, required]) => [job, { result: required ? 'success' : 'skipped' }])) };
}
for (const [name, files] of fixtures) test(`aggregate accepts only declared unaffected skips: ${name}`, () => { assert.deepEqual(evaluateGate(needsFor(classifyChanges(files))), []); });
for (const result of ['failure', 'cancelled', 'skipped', 'missing', 'neutral', 'timed_out']) test(`aggregate rejects required ${result}`, () => {
  const needs = needsFor(classifyChanges(['ui/src/App.tsx']));
  needs.browser = result === 'missing' ? undefined : { result };
  assert.ok(evaluateGate(needs).length);
});
test('aggregate rejects missing/failed classification and inconsistent derived flags', () => {
  assert.ok(evaluateGate({}).length);
  const needs = needsFor(classifyChanges(['crates/control/src/service.rs']));
  needs.changes.outputs.windows = 'false'; needs.windows.result = 'skipped';
  assert.ok(evaluateGate(needs).length);
  delete needs.changes.outputs.ui; assert.ok(evaluateGate(needs).length);
});
test('aggregate requires only the affected documentation or website check', () => {
  const docs = needsFor(classifyChanges(['docs/README.md']));
  assert.equal(docs.docs.result, 'success');
  assert.equal(docs.site.result, 'skipped');
  const site = needsFor(classifyChanges(['site/compare.html']));
  assert.equal(site.site.result, 'success');
  assert.equal(site.docs.result, 'skipped');
  assert.equal(site.windows.result, 'skipped');
  assert.equal(site.browser.result, 'skipped');
});
test('aggregate rejects even an unnecessary failed check', () => {
  const needs = needsFor(classifyChanges(['docs/README.md'])); needs.browser.result = 'failure'; assert.ok(evaluateGate(needs).length);
});

test('gate process fails closed for invalid JSON, cancellation and skipped required jobs', () => {
  const needs = needsFor(classifyChanges(['ui/src/App.tsx']));
  const gate = new URL('./gate.mjs', import.meta.url);
  const run = value => spawnSync(process.execPath, [fileURLToPath(gate)], { env: { ...process.env, NEEDS_RESULTS: value, GITHUB_STEP_SUMMARY: '' } });
  assert.equal(run(JSON.stringify(needs)).status, 0);
  for (const value of ['null', '{', '{}']) assert.notEqual(run(value).status, 0);
  for (const result of ['cancelled', 'skipped', 'failure']) {
    needs.browser.result = result;
    assert.notEqual(run(JSON.stringify(needs)).status, 0);
  }
});

test('the synthetic soak never reads real logs and fails a changed real folder', () => {
  const script = readFileSync(new URL('../../tools/quality/run-app-soak.ps1', import.meta.url), 'utf8');
  // A C-style block comment is not PowerShell and once made this path throw.
  assert.doesNotMatch(script, /\/\*/);
  assert.doesNotMatch(script, /AudioRouter\\logs\\backend\.jsonl/);
  assert.doesNotMatch(script, /\$externalWriter/);
  assert.match(script, /not isolated, writer unknown/);
  // A changed real folder is not excused by another process's log line.
  assert.match(script, /if \(\$Synthetic -and -not \$isolated\) \{ throw/);
});

// Keep this independent of npm packages: the policy job must run before installs.
// actionlint validates workflow syntax; these assertions pin the policy wiring.
test('CI invokes the shared full inventory and gates every classified job', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/ci.yml', import.meta.url), 'utf8');
  const selected = new Set([...workflow.matchAll(/verify\.mjs --checks ([\w,-]+)/g)].flatMap(match => match[1].split(',')));
  const expected = fullChecks(classifyChanges([], { full: true }));
  assert.deepEqual([...selected].sort(), expected.sort());
  for (const id of selected) assert.ok(Object.hasOwn(checks, id));
  assert.deepEqual(checks.browser[0].args, ['--prefix', 'ui', 'run', 'e2e:ci']);
  assert.ok(workflow.includes('audiorouter-bundled-asset-guard-*'));
  assert.match(workflow, /quality-gate:\s+name: Quality gate\s+if: always\(\)\s+needs: \[changes, docs, site, policy, supply-chain, windows, ui, release, browser-prepare, browser, streamdeck\]/);
  assert.match(workflow, /NEEDS_RESULTS: \$\{\{ toJSON\(needs\) \}\}/);
  assert.match(workflow, /node tools\/quality\/gate\.mjs/);
  assert.match(workflow, /node tools\/quality\/policy\.mjs --github --event/);
  for (const area of [...areas, 'windows', 'rust']) assert.ok(workflow.includes(`${area}: \${{ steps.detect.outputs.${area} }}`), area);
});

test('nightly measurements never write to main', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/quality.yml', import.meta.url), 'utf8');
  assert.doesNotMatch(workflow, /contents: write|git push|git commit/);
  assert.doesNotMatch(workflow, /quality-history-update|publish-readme-coverage/);
});

test('nightly backend-response timing is not compared to the UI-ready budget', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/quality.yml', import.meta.url), 'utf8');
  const summary = workflow.match(/@\('## Startup \(NFR-14, backend part\)'[\s\S]*?Add-Content \$env:GITHUB_STEP_SUMMARY/)?.[0];
  assert.ok(summary, 'backend startup summary is present');
  assert.doesNotMatch(summary, /UI ready ≤|3 s warm|8 s cold/);
  assert.match(summary, /Report only; not UI readiness/);
  assert.match(summary, /Packaged UI readiness is measured separately/);
});

test('daily quality history is published to the unprotected data branch, never main', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/quality-history.yml', import.meta.url), 'utf8');
  assert.match(workflow, /workflows: \["AudioRouter quality \(nightly\)"\]/);
  assert.match(workflow, /--name quality-history-collected/);
  assert.match(workflow, /git push origin quality-data/);
  assert.doesNotMatch(workflow, /push origin (main|HEAD:main)/);
  assert.match(workflow, /permissions:\s+actions: read\s+contents: write/);
});

test('daily quality collection retains cumulative history outside the cache', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/quality.yml', import.meta.url), 'utf8');
  assert.match(workflow, /cron: "17 3 \* \* \*"/);
  assert.match(workflow, /name: quality-history-collected\s+path: quality-history.csv\s+if-no-files-found: error\s+retention-days: 90/);
});

test('nightly quality runs the bounded fuzz targets at a bounded scale', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/quality.yml', import.meta.url), 'utf8');
  const job = workflow.match(/\n  fuzz:\n[\s\S]*?(?=\n  # NFR-14|\n  startup:)/)?.[0] ?? '';
  assert.ok(job, 'quality.yml has a fuzz job');
  assert.match(job, /timeout-minutes: 60\n/);
  assert.match(job, /AUDIOROUTER_FUZZ_SCALE: \$\{\{ inputs\.fuzz_scale \|\| '10' \}\}/);
  assert.match(job, /\$scale -lt 1 -or \$scale -gt 50\) \{/);
  assert.match(workflow, /fuzz_scale:\s+description: [^\n]+\s+required: false\s+default: "10"/);
  // Every fuzz test file in the repository is run by the job, so a new target
  // cannot be added without the nightly covering it.
  const covered = [
    ['audiorouter-protocol', 'bounded_fuzz'], ['audiorouter-protocol', 'network_fuzz'],
    ['audiorouter-plugin-host', 'bounded_fuzz'], ['audiorouter-engine', 'bounded_fuzz'],
    ['audiorouter-storage', 'bounded_fuzz'], ['audiorouter-recording', 'bounded_fuzz'],
  ];
  for (const [crate, test] of covered) {
    assert.match(job, new RegExp(`'-p', '${crate}'[^}]*'--test', '${test}'`), `${crate} ${test}`);
  }
  assert.match(job, /'-p', 'audiorouter-control', '--lib', 'bounded_fuzz_tests'/);
  const crates = new URL('../../crates/', import.meta.url);
  for (const crate of readdirSync(crates)) {
    const tests = new URL(`${crate}/tests/`, crates);
    if (!existsSync(tests)) continue;
    for (const file of readdirSync(tests).filter(name => /fuzz\.rs$/.test(name))) {
      const name = file.replace(/\.rs$/, '');
      assert.ok(covered.some(([c, t]) => c === `audiorouter-${crate}` && t === name), `${crate}/tests/${file} is not run by the nightly fuzz job`);
    }
  }
  assert.doesNotMatch(job, /contents: write|git push|git commit/);
});

test('nightly quality records Edge first-pass failures and retries in the trend table', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/quality.yml', import.meta.url), 'utf8');
  const browser = workflow.match(/\n  browser:\n[\s\S]*?(?=\n  browser-trend:)/)?.[0] ?? '';
  assert.ok(browser, 'quality.yml has an Edge suite job');
  assert.match(browser, /PLAYWRIGHT_JSON_OUTPUT_NAME: .*report-\$\{\{ matrix\.shard \}\}\.json/);
  assert.match(browser, /name: playwright-report-\$\{\{ matrix\.shard \}\}/);
  assert.match(browser, /node tools\/quality\/browser-ci\.mjs run/);
  const trend = workflow.match(/\n  browser-trend:\n[\s\S]*?(?=\n  trend:)/)?.[0] ?? '';
  assert.ok(trend, 'quality.yml summarizes the Edge reports');
  assert.match(trend, /test-trend\.mjs playwright --expect-shards 1,2,3,4 --env/);
  assert.doesNotMatch(trend, /files\.Count -eq 0/);
  assert.match(trend, /all four shard reports are required|All four shard reports are required/i);
  assert.match(workflow, /browser_total browser_first_pass_failures browser_retried_tests browser_flaky browser_failed browser_skipped browser_duration_s run_url/);
  assert.match(workflow, /columns mean the Edge report artifacts were not retained/);
  const ci = readFileSync(new URL('../../.github/workflows/ci.yml', import.meta.url), 'utf8');
  assert.match(ci, /PLAYWRIGHT_JSON_OUTPUT_NAME: .*report-\$\{\{ matrix\.shard \}\}\.json/);
  assert.match(ci, /name: playwright-report-\$\{\{ matrix\.shard \}\}/);
});

test('nightly packaged shell smoke uses the built release binary and retains failure evidence', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/quality.yml', import.meta.url), 'utf8');
  assert.match(workflow, /name: Packaged WebView2 smoke[\s\S]*?packaged-shell-smoke\.mjs', '--shell', 'src-tauri\/target\/release\/audiorouter-shell\.exe'/);
  assert.match(workflow, /name: Upload packaged WebView2 smoke evidence\s+if: always\(\)/);
  assert.match(workflow, /name: packaged-webview-smoke/);
  assert.match(workflow, /audiorouter-packaged-shell-smoke\/\*\.zip/);
  assert.match(workflow, /name: Qualify packaged smoke guards[\s\S]*?qualify-packaged-shell-smoke\.mjs', '--shell', 'src-tauri\/target\/release\/audiorouter-shell\.exe'/);
  assert.match(workflow, /name: Upload packaged smoke qualification evidence\s+if: always\(\)/);
  assert.match(workflow, /audiorouter-packaged-shell-qualification\/\*\/\*\.zip/);
  for (const extension of ['jsonl', 'panic']) {
    assert.ok(workflow.includes(`audiorouter-packaged-shell-smoke/*.${extension}`));
    assert.ok(workflow.includes(`audiorouter-packaged-shell-qualification/*/*.${extension}`));
  }
  assert.match(workflow, /ensure-webview2\.ps1.*-InstallMissing/);
  assert.equal((workflow.match(/standard-user-process\.ps1 -Executable/g) ?? []).length, 2);
  assert.match(workflow, /node --test tools\/quality\/standard-user\.test\.mjs/);
  assert.match(workflow, /audiorouter-packaged-shell-qualification\/launch-token\.json/);
  assert.match(workflow, /name: Upload standard-user launcher evidence\s+if: always\(\)/);
});

test('packaged smoke isolates state and removes inherited permission and one-shot debugger probes', () => {
  const inherited = {
    Path: 'keep-windows-runtime-path',
    TEMP: 'keep-temp',
    audiorouter_allow_device_admin: '1',
    AudioRouter_Control_Pipe: 'daily-pipe',
    AUDIOROUTER_STARTUP_METRICS: 'daily-metrics',
    AudioRouter_Shell_Probe_File: 'create-only-marker',
    WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER: '1',
    WebView2_Pipe_For_Script_Debugger: 'debugger-pipe',
    LocalAppData: 'daily-data',
    AppData: 'daily-roaming',
    audiorouter_database: 'daily-database',
    webview2_user_data_folder: 'daily-browser-profile',
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--inherited-debug-flags',
  };
  const before = { ...inherited };
  const paths = { database: 'smoke-database', localAppData: 'smoke-data', appData: 'smoke-roaming', webview: 'smoke-browser-profile' };
  const env = packagedShellEnvironment(inherited, paths);
  assert.deepEqual(inherited, before);
  assert.equal(env.Path, inherited.Path);
  assert.equal(env.TEMP, inherited.TEMP);
  assert.equal(env.AUDIOROUTER_DATABASE, paths.database);
  assert.equal(env.LOCALAPPDATA, paths.localAppData);
  assert.equal(env.APPDATA, paths.appData);
  assert.equal(env.WEBVIEW2_USER_DATA_FOLDER, paths.webview);
  assert.match(env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS, /--remote-debugging-address=127\.0\.0\.1/);
  assert.match(env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS, /--remote-allow-origins=http:\/\/localhost$/);
  const forbidden = ['AUDIOROUTER_ALLOW_DEVICE_ADMIN', 'AUDIOROUTER_CONTROL_PIPE', 'AUDIOROUTER_STARTUP_METRICS', 'AUDIOROUTER_SHELL_PROBE_FILE', 'WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER', 'WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER'];
  assert.deepEqual(Object.keys(env).filter(key => forbidden.includes(key.toUpperCase())), []);
  for (const key of ['LOCALAPPDATA', 'APPDATA', 'AUDIOROUTER_DATABASE', 'WEBVIEW2_USER_DATA_FOLDER', 'WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS']) {
    assert.deepEqual(Object.keys(env).filter(candidate => candidate.toUpperCase() === key), [key]);
  }
});

test('strict shell Clippy covers every feature after building current embedded UI', () => {
  const commands = checks['rust-clippy'];
  assert.deepEqual(commands[0].args, ['--prefix', 'ui', 'run', 'build']);
  for (const command of commands.filter(command => command.executable === 'cargo')) assert.ok(command.args.includes('--all-features'));
  const workflow = readFileSync(new URL('../../.github/workflows/ci.yml', import.meta.url), 'utf8');
  assert.ok(workflow.indexOf('name: Install UI dependencies') < workflow.indexOf('name: Strict Clippy'));
  assert.match(workflow, /name: Install UI dependencies\s+if: needs.changes.outputs.backend == 'true' \|\| needs.changes.outputs.ui == 'true' \|\| needs.changes.outputs.release == 'true'/);
});

test('artifact names are unique within each workflow job', () => {
  for (const file of ['ci.yml', 'quality.yml']) {
    const workflow = readFileSync(new URL('../../.github/workflows/' + file, import.meta.url), 'utf8');
    for (const job of workflow.split(/^  (?=[a-z][\w-]*:)/m)) {
      const names = [...job.matchAll(/uses: actions\/upload-artifact@[^\n]*\r?\n\s+with:\r?\n\s+name: ([^\r\n]+)/g)].map(match => match[1]);
      assert.equal(new Set(names).size, names.length, file + ': duplicate artifact in job ' + job.split('\n')[0]);
    }
  }
});
