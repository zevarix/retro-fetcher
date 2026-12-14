import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { keyFile, validateKey, selectPages, notifyPages } from './notify-indexnow.mjs';

const root = 'https://retrofetcher.com/';
const docs = root + 'docs/';
const marker = root + keyFile;
const endpoint = 'https://api.indexnow.org/indexnow';
const sitemap = '<urlset><url><loc>' + root + '</loc></url><url><loc>' + docs + '</loc></url></urlset>';
const keyBytes = await readFile(new URL('../public/' + keyFile, import.meta.url));
const page = Buffer.from('reviewed page');
const readArtifact = async file => file === keyFile ? keyBytes : page;

test('marker agrees with the public key filename', () => {
  assert.match(validateKey(keyBytes), /^[a-f0-9]{32}$/);
  assert.throws(() => validateKey(Buffer.from('invalid')), /Invalid public/);
});

test('selects only distinct canonical sitemap paths', () => {
  assert.deepEqual(selectPages(sitemap, ['/', '/docs/']), [
    { url: root, file: './index.html' }, { url: docs, file: './docs/index.html' },
  ]);
  for (const paths of [[], ['/', '/'], ['https://example.com/'], ['/../'], ['/docs'], ['/docs/?q=x'], ['/missing/'], ['/docs/#x']]) {
    assert.throws(() => selectPages(sitemap, paths));
  }
});

test('submits only the selected verified canonical pages', async () => {
  for (const status of [200, 202]) {
    const calls = [];
    const result = await notifyPages(sitemap, ['/', '/docs/'], readArtifact, async (url, options) => {
      calls.push(url);
      if (url === marker) return new Response(keyBytes);
      if (url === root || url === docs) return new Response(page);
      assert.equal(url, endpoint);
      assert.equal(options.method, 'POST');
      assert.equal(options.redirect, 'error');
      assert.deepEqual(JSON.parse(options.body), {
        host: 'retrofetcher.com', key: validateKey(keyBytes), keyLocation: marker, urlList: [root, docs],
      });
      return new Response(null, { status });
    });
    assert.deepEqual(result, { status, urls: [root, docs] });
    assert.deepEqual(calls, [marker, root, docs, endpoint]);
  }
});

test('blocks submission if any page or key is missing or mismatched', async () => {
  for (const broken of [marker, root, docs]) {
    for (const body of ['', 'changed']) {
      await assert.rejects(notifyPages(sitemap, ['/', '/docs/'], readArtifact, async url => {
        assert.notEqual(url, endpoint);
        return new Response(url === broken ? body : url === marker ? keyBytes : page);
      }), /Live (length differs|bytes differ)/);
    }
  }
});

test('does not retry rejected or uncertain POSTs', async () => {
  for (const status of [403, 429, 500, 'network']) {
    let posts = 0;
    await assert.rejects(notifyPages(sitemap, ['/'], readArtifact, async url => {
      if (url === marker) return new Response(keyBytes);
      if (url === root) return new Response(page);
      assert.equal(url, endpoint);
      posts++;
      if (status === 'network') throw new Error('connection lost');
      return new Response(null, { status });
    }));
    assert.equal(posts, 1);
  }
});
