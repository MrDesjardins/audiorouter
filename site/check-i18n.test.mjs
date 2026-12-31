import test from 'node:test';
import assert from 'node:assert/strict';
import {
  elementIds, englishRuns, englishThousands, hasUppercase, htmlLang, leftoverEnglish, localRefs, notices, resolveRef,
} from './check-i18n.mjs';

test('element ids come back in document order and ignore scripts and comments', () => {
  const html = '<main id="a"><section class="x" id="b"></section><!-- <i id="no"> --><script>const s=\'<p id="no2">\'</script><p data-id="no3" id="c"></p></main>';
  assert.deepEqual(elementIds(html), ['a', 'b', 'c']);
});

test('html lang is read, and a missing one is null', () => {
  assert.equal(htmlLang('<!doctype html><html lang="zh-Hans" data-not-found><head>'), 'zh-Hans');
  assert.equal(htmlLang('<html><head>'), null);
});

test('data-notice markers are collected sorted', () => {
  assert.deepEqual(notices('<small data-notice="unsigned"></small><p data-notice="privacy"></p>'), ['privacy', 'unsigned']);
  assert.deepEqual(notices('<p>none</p>'), []);
});

test('local references skip external, fragment and data links and drop query and fragment', () => {
  const html = '<a href="https://x.org/a">x</a><a href="#top">t</a><a href="mailto:a@b.c">m</a><a href="//cdn.x/y.js">c</a>'
    + '<a href="download.html#support">d</a><img src="../assets/mark.svg?v=2"><link href="/assets/site.css"><!-- <a href="gone.html"> -->';
  assert.deepEqual(localRefs(html), ['download.html', '../assets/mark.svg', '/assets/site.css']);
});

test('references resolve against the page, with a root slash meaning the site root', () => {
  assert.equal(resolveRef('fr/tools/duck.html', '../index.html'), 'fr/index.html');
  assert.equal(resolveRef('fr/tools/duck.html', '../../assets/site.css'), 'assets/site.css');
  assert.equal(resolveRef('fr/404.html', '/assets/site.css'), 'assets/site.css');
  assert.equal(resolveRef('fr/404.html', '/fr/'), 'fr/index.html');
  assert.equal(resolveRef('index.html', 'tools/'), 'tools/index.html');
});

test('uppercase is detected', () => {
  assert.equal(hasUppercase('zh-Hans/index.html'), true);
  assert.equal(hasUppercase('zh-hans/tools/duck.html'), false);
});

test('four common English words in a row are leftover English; French and Chinese are not', () => {
  assert.equal(englishRuns('Choose the output from your list').length, 1);
  assert.deepEqual(englishRuns('Choisissez la sortie dans votre liste'), []);
  assert.deepEqual(englishRuns('在列表中选择输出设备'), []);
  assert.deepEqual(englishRuns('This is it'), []);
});

test('product names are allowed and break a run instead of joining words around them', () => {
  assert.deepEqual(englishRuns('Envoyez le son vers Discord and OBS with the app'), []);
  assert.deepEqual(englishRuns('VB-Cable, Stream Deck, VST3, MCP, API, WAV, FLAC, GitHub, Windows'), []);
  assert.deepEqual(englishRuns('the Discord and the OBS'), []);
});

test('leftover English is found in text and attributes but not in code or lang="en" quotes', () => {
  const html = '<html lang="fr"><body><p>Bonjour</p><code>use the app with the output</code>'
    + '<q lang="en">use the app with the output</q><img alt="Choose the output from your list">'
    + '<p>Choose the output from your list</p></body></html>';
  const found = leftoverEnglish(html);
  assert.equal(found.length, 2);
  assert.ok(found.every((f) => f.fragment === 'Choose the output from your list'));
});

test('per-language exclusions ignore ordinary Polish and Turkish words without weakening French', () => {
  const polish = 'to do we my by no one';
  assert.equal(englishRuns(polish, 4, 'fr').length, 1);
  assert.deepEqual(englishRuns(polish, 4, 'pl'), []);
  const turkish = 'can it in is';
  assert.equal(englishRuns(turkish, 4, 'fr').length, 1);
  assert.deepEqual(englishRuns(turkish, 4, 'tr'), []);
  // A real English run is still found after an excluded first word.
  assert.deepEqual(englishRuns('can you choose the file', 4, 'tr'), ['you choose the file']);
  const html = '<html lang="pl"><body><p>to do we my by no one</p>'
    + '<p>Choose the output from your list</p></body></html>';
  const found = leftoverEnglish(html, 'pl');
  assert.equal(found.length, 1);
  assert.equal(found[0].fragment, 'Choose the output from your list');
  assert.equal(found[0].run, 'choose the output from your');
  assert.equal(leftoverEnglish(html).length, 2);
});

test('an excluded word inside an English sentence neither counts nor ends the run', () => {
  // Three countable words on each side of "to": below the limit if "to" ended the run.
  assert.deepEqual(englishRuns('you can use to open the', 4, 'pl'), ['you can use open the']);
  assert.deepEqual(englishRuns('when you choose it for your', 4, 'tr'), ['when you choose for your']);
  // Excluded words alone never reach the limit.
  assert.deepEqual(englishRuns('you can to do we my', 4, 'pl'), []);
});

test('an English thousands comma is refused where the comma is the decimal mark', () => {
  for (const lang of ['fr', 'pl', 'ru', 'tr']) {
    assert.deepEqual(englishThousands('1,500 Hz to 20,000 Hz', lang), ['1,500', '20,000']);
    assert.deepEqual(englishThousands('1500 Hz, 20 000 Hz, 20.000 Hz', lang), []);
    // Decimals and number lists stay allowed.
    assert.deepEqual(englishThousands('1,5 dB, 0,125 s, 2, 4 i 8', lang), []);
  }
  assert.deepEqual(englishThousands('1,500 Hz', 'zh-Hans'), []);
});
