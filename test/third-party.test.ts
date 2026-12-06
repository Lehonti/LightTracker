import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { linkedCrates, NOTICES, thirdPartyNotices } from '../scripts/third-party.ts';
import { ROOT } from '../scripts/version.ts';

test('the third-party notices are what scripts/third-party.ts writes: a section for each crate the programs link', () => {
  const crates = linkedCrates();
  const notices = readFileSync(join(ROOT, NOTICES), 'utf8');
  assert.equal(notices, thirdPartyNotices(crates), 'node scripts/third-party.ts > data/THIRD-PARTY-LICENSES.txt');
  const sections = [...notices.matchAll(/^={78}\n(\S+) (\S+) \(/gm)].map((match) => `${match[1] ?? ''} ${match[2] ?? ''}`);
  assert.deepEqual(sections, crates.map((crate) => `${crate.name} ${crate.version}`));
  const names = new Set(crates.map((crate) => crate.name));
  for (const name of ['alsa-sys', 'windows-sys', 'gtk4', 'libm', 'wasmi']) assert.ok(names.has(name), name);
  for (const name of ['proc-macro2', 'syn', 'quote']) assert.ok(!names.has(name), name);
  assert.match(notices, /^Permission is hereby granted, free of charge/m);
  assert.match(notices, /^ {0,40}Apache License\n/m);
});
