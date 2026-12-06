import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  MOD_FILTERS,
  type ModFilter,
  clampGainDb,
  DEFAULT_MOD_FILTER,
  DEFAULT_INTERPOLATION,
  GAIN_DB,
  INTERPOLATION_MODES,
  type InterpolationMode,
} from '../web/src/lib/engine/protocol.ts';
import { rowsOf } from '../web/src/lib/module.ts';
import type { ShippedWasmHost, SongSession } from '../web/src/lib/wasm-host.ts';
import { specialFixtureBytes } from './support/corpus.ts';
import { createNodeShippedHost } from './support/wasm-host.ts';

interface OpenHost {
  readonly label: string;
  openSong(bytes: Uint8Array): SongSession;
}

function buildOpenHosts(): readonly OpenHost[] {
  const shippedCached = createNodeShippedHost({ cacheRenderViews: true });
  const shippedUncached = createNodeShippedHost({ cacheRenderViews: false });

  const unwrap = (label: string, res: ReturnType<ShippedWasmHost['openSong']>): SongSession => {
    if (!res.ok) {
      assert.fail(`${label}: unexpected openSong error ${res.error.kind}`);
    }
    return res.value;
  };

  return [
    { label: 'shipped-cached', openSong: (bytes) => unwrap('shipped-cached', shippedCached.openSong(bytes)) },
    { label: 'shipped-uncached', openSong: (bytes) => unwrap('shipped-uncached', shippedUncached.openSong(bytes)) },
  ];
}

const MULTI_SONG_S3M = specialFixtureBytes('features-multi.s3m');
const SHORT_LOOPING_S3M = specialFixtureBytes('features-short.s3m');
const NOISE_MOD = specialFixtureBytes('features-noise.mod');
const MSG_669 = specialFixtureBytes('features-msg.669');
const MSG_MTM = specialFixtureBytes('features-msg.mtm');
const MSG_ULT = specialFixtureBytes('features-msg.ult');
const MSG_FAR = specialFixtureBytes('features-msg.far');

function rms(buf: Float32Array): number {
  let sum = 0;
  for (let i = 0; i < buf.length; i++) {
    const v = buf[i] ?? 0;
    sum += v * v;
  }
  return Math.sqrt(sum / Math.max(1, buf.length));
}

test('sub-songs, extraOrders, unified rowsOf, and sub-song playback match across shipped cached and uncached hosts', () => {
  const hosts = buildOpenHosts();
  const renderedSong0: Float32Array[] = [];
  const renderedSong1: Float32Array[] = [];

  for (const host of hosts) {
    const song = host.openSong(MULTI_SONG_S3M);
    try {
      const mod = song.facts().module;
      assert.equal(mod.orders.length, 1, `${host.label}: song 0 keeps 1 order`);
      assert.ok(mod.extraOrders !== undefined, `${host.label}: extraOrders populated`);
      assert.deepEqual(mod.extraOrders.orders, [1]);
      assert.equal(rowsOf(mod, 0), 64);
      assert.equal(rowsOf(mod, 1), 64);

      assert.equal(song.songCount(), 2, `${host.label}: two songs discovered`);
      const pass0 = song.measure(48_000);
      const pass0ViaSong = song.measureSong(0, 48_000);
      assert.deepEqual(pass0ViaSong, pass0, `${host.label}: measureSong(0) matches measure()`);
      const pass1 = song.measureSong(1, 48_000);
      assert.ok(pass1.frames > pass0.frames, `${host.label}: song 1 (8 rows) is longer than song 0 (4 rows)`);

      assert.throws(() => song.measureSong(2, 48_000), RangeError);
      assert.throws(() => song.measureSong(-1, 48_000), RangeError);
      assert.throws(() => song.measureSong(0.5, 48_000), RangeError);
      assert.throws(() => song.engine({ sampleRate: 48_000, mode: 'pass', song: 2 }), RangeError);
      assert.throws(() => song.engine({ sampleRate: 48_000, mode: 'pass', song: -1 }), RangeError);

      const eng0 = song.engine({ sampleRate: 48_000, mode: 'pass', song: 0 });
      const eng1 = song.engine({ sampleRate: 48_000, mode: 'pass', song: 1 });
      try {
        assert.equal(eng0.view().order, 0);
        assert.equal(eng1.view().order, 1);

        const l0 = new Float32Array(2048);
        const r0 = new Float32Array(2048);
        eng0.render(l0, r0, 2048, 0);

        const l1 = new Float32Array(2048);
        const r1 = new Float32Array(2048);
        eng1.render(l1, r1, 2048, 0);

        assert.ok(rms(l0) > 1e-3, `${host.label}: song 0 audible`);
        assert.ok(rms(r1) > 1e-3, `${host.label}: song 1 audible`);
        assert.notDeepEqual(l0, l1, `${host.label}: song 0 and song 1 produce distinct audio`);
        renderedSong0.push(l0);
        renderedSong1.push(l1);
      } finally {
        eng0.free();
        eng1.free();
      }
    } finally {
      song.free();
    }
  }

  for (let i = 1; i < hosts.length; i++) {
    assert.deepEqual(renderedSong0[i], renderedSong0[0], `song 0 bit-identical across hosts (${hosts[i]?.label})`);
    assert.deepEqual(renderedSong1[i], renderedSong1[0], `song 1 bit-identical across hosts (${hosts[i]?.label})`);
  }

  for (const host of hosts) {
    const song = host.openSong(SHORT_LOOPING_S3M);
    try {
      const mod = song.facts().module;
      assert.equal('extraOrders' in mod, false, `${host.label}: single-song module omits extraOrders key`);
      assert.equal(song.songCount(), 1);
      assert.throws(() => song.measureSong(1, 48_000), RangeError);
      assert.throws(() => song.engine({ sampleRate: 48_000, mode: 'pass', song: 1 }), RangeError);
    } finally {
      song.free();
    }
  }
});

test('sample interpolation modes and master gain dB match bit-for-bit across shipped cached and uncached hosts', () => {
  const hosts = buildOpenHosts();
  const byMode = new Map<InterpolationMode, Float32Array[]>();
  for (const mode of INTERPOLATION_MODES) byMode.set(mode, []);
  const byGain = new Map<number, Float32Array[]>();
  for (const db of [-24, 0, 12]) byGain.set(db, []);

  for (const host of hosts) {
    const song = host.openSong(SHORT_LOOPING_S3M);
    try {
      for (const mode of INTERPOLATION_MODES) {
        const eng = song.engine({ sampleRate: 48_000, mode: 'pass' });
        try {
          assert.equal(eng.interpolation(), DEFAULT_INTERPOLATION);
          eng.setInterpolation(mode);
          assert.equal(eng.interpolation(), mode);
          const left = new Float32Array(512);
          const right = new Float32Array(512);
          eng.render(left, right, 512, 0);
          byMode.get(mode)?.push(left);
        } finally {
          eng.free();
        }
      }

      const engGain = song.engine({ sampleRate: 48_000, mode: 'pass' });
      try {
        assert.equal(engGain.gainDb(), GAIN_DB.neutral);
        engGain.setGainDb(-0);
        assert.ok(Object.is(engGain.gainDb(), 0), `${host.label}: -0 normalizes to +0`);
        engGain.setGainDb(-100);
        assert.equal(engGain.gainDb(), clampGainDb(-100));
        engGain.setGainDb(100);
        assert.equal(engGain.gainDb(), clampGainDb(100));
        engGain.setGainDb(-6);
        assert.throws(() => engGain.setGainDb(Number.NaN), RangeError);
        assert.equal(engGain.gainDb(), -6, `${host.label}: NaN leaves prior gain unchanged`);
        assert.throws(() => engGain.setInterpolation('invalid' as InterpolationMode), RangeError);
      } finally {
        engGain.free();
      }

      for (const db of [-24, 0, 12]) {
        const eng = song.engine({ sampleRate: 48_000, mode: 'pass' });
        try {
          eng.setGainDb(db);
          const left = new Float32Array(512);
          const right = new Float32Array(512);
          eng.render(left, right, 512, 0);
          byGain.get(db)?.push(left);
        } finally {
          eng.free();
        }
      }
    } finally {
      song.free();
    }
  }

  const noneBuf = byMode.get('none')?.[0];
  const linBuf = byMode.get('linear')?.[0];
  const cubBuf = byMode.get('cubic')?.[0];
  assert.ok(noneBuf !== undefined && linBuf !== undefined && cubBuf !== undefined);
  assert.notDeepEqual(noneBuf, linBuf, 'none vs linear interpolation differ');
  assert.notDeepEqual(linBuf, cubBuf, 'linear vs cubic interpolation differ');
  for (const mode of INTERPOLATION_MODES) {
    const list = byMode.get(mode) ?? [];
    for (let i = 1; i < list.length; i++) {
      assert.deepEqual(list[i], list[0], `interpolation=${mode} bit-identical across hosts`);
    }
  }

  const quiet = byGain.get(-24)?.[0];
  const unity = byGain.get(0)?.[0];
  const boosted = byGain.get(12)?.[0];
  assert.ok(quiet !== undefined && unity !== undefined && boosted !== undefined);
  assert.ok(rms(quiet) < rms(unity) && rms(unity) < rms(boosted), 'gain scaling is strictly monotonic');
  for (const db of [-24, 0, 12]) {
    const list = byGain.get(db) ?? [];
    for (let i = 1; i < list.length; i++) {
      assert.deepEqual(list[i], list[0], `gainDb=${String(db)} bit-identical across hosts`);
    }
  }
});

test('Amiga outputs match bit-for-bit across shipped cached and uncached hosts, act on a MOD, and leave an S3M as it is', () => {
  const songs = { mod: NOISE_MOD, s3m: SHORT_LOOPING_S3M } as const;
  const frames = 40 * 5760;
  const hosts = buildOpenHosts();
  const heard = new Map<string, Float32Array[]>();

  for (const host of hosts) {
    for (const [format, bytes] of Object.entries(songs)) {
      const song = host.openSong(bytes);
      try {
        for (const model of MOD_FILTERS) {
          const eng = song.engine({ sampleRate: 48_000, mode: 'pass' });
          try {
            assert.equal(eng.modFilter(), DEFAULT_MOD_FILTER);
            eng.setModFilter(model);
            assert.equal(eng.modFilter(), model);
            assert.throws(() => eng.setModFilter('a3000' as ModFilter), RangeError);
            assert.equal(eng.modFilter(), model, `${host.label}: an unknown output leaves the chosen one`);
            const left = new Float32Array(frames);
            const right = new Float32Array(frames);
            for (let done = 0; done < frames; done += 4096) eng.render(left, right, Math.min(4096, frames - done), done);
            const key = `${format}:${model}`;
            heard.set(key, [...(heard.get(key) ?? []), left]);
          } finally {
            eng.free();
          }
        }
      } finally {
        song.free();
      }
    }
  }

  const bytesOf = (samples: Float32Array | undefined): Uint8Array =>
    samples === undefined ? new Uint8Array(0) : new Uint8Array(samples.buffer, samples.byteOffset, samples.byteLength);
  for (const [key, list] of heard) {
    assert.equal(list.length, hosts.length);
    for (let i = 1; i < list.length; i++) {
      assert.equal(Buffer.compare(bytesOf(list[i]), bytesOf(list[0])), 0, `${key} bit-identical across hosts`);
    }
  }
  const first = (key: string): Uint8Array => bytesOf(heard.get(key)?.[0]);
  assert.notEqual(Buffer.compare(first('mod:a500'), first('mod:off')), 0, 'an A500 filters the MOD');
  assert.notEqual(Buffer.compare(first('mod:a1200'), first('mod:off')), 0, 'an A1200 filters the MOD');
  assert.notEqual(Buffer.compare(first('mod:a1200'), first('mod:a500')), 0, 'the two machines differ');
  assert.equal(Buffer.compare(first('s3m:a500'), first('s3m:off')), 0, 'an S3M plays unfiltered through an A500');
  assert.equal(Buffer.compare(first('s3m:a1200'), first('s3m:off')), 0, 'an S3M plays unfiltered through an A1200');
});

test('module messages decode identically for 669, MTM, FAR, and ULT across shipped cached and uncached hosts', () => {
  const hosts = buildOpenHosts();

  for (const host of hosts) {
    const s669 = host.openSong(MSG_669);
    try {
      const m = s669.facts().module;
      assert.deepEqual(m.message, ['Line One Title', 'Second Line', 'Third Line'], `${host.label}: 669 message`);
      assert.equal(m.title, m.message?.[0], `${host.label}: 669 title equals message[0]`);
    } finally {
      s669.free();
    }

    const smtm = host.openSong(MSG_MTM);
    try {
      assert.deepEqual(smtm.facts().module.message, ['MTM Comment 1', 'MTM Comment 2'], `${host.label}: MTM message`);
    } finally {
      smtm.free();
    }

    const sult = host.openSong(MSG_ULT);
    try {
      assert.deepEqual(sult.facts().module.message, ['ULT Line A', 'ULT Line B'], `${host.label}: ULT message`);
    } finally {
      sult.free();
    }

    const sfar = host.openSong(MSG_FAR);
    try {
      assert.deepEqual(sfar.facts().module.message, ['FAR Note'], `${host.label}: FAR message`);
    } finally {
      sfar.free();
    }

    const ss3m = host.openSong(SHORT_LOOPING_S3M);
    try {
      assert.equal('message' in ss3m.facts().module, false, `${host.label}: S3M omits message`);
    } finally {
      ss3m.free();
    }
  }
});

test('loopCount increments on loop-mode pass wraps, stays 0 in pass mode, survives setMode, and resets on seek', () => {
  const hosts = buildOpenHosts();

  for (const host of hosts) {
    const song = host.openSong(SHORT_LOOPING_S3M);
    try {
      const pass = song.measure(48_000);
      assert.ok(pass.frames > 0 && pass.frames < 48_000, `${host.label}: short pass (${String(pass.frames)} frames)`);

      const loopEng = song.engine({ sampleRate: 48_000, mode: 'loop' });
      try {
        assert.equal(loopEng.loopCount(), 0);
        assert.equal(loopEng.view().loopCount, 0);

        const chunk = new Float32Array(256);
        const chunkR = new Float32Array(256);
        const targetFrames = Math.ceil(pass.frames * 2.5);
        for (let rendered = 0; rendered < targetFrames; rendered += 256) {
          loopEng.render(chunk, chunkR, 256, 0);
        }
        const wrapped = loopEng.loopCount();
        assert.equal(wrapped, 2, `${host.label}: loopCount reached ${String(wrapped)} after 2.5 passes`);
        assert.equal(loopEng.view().loopCount, wrapped, `${host.label}: view().loopCount matches loopCount()`);

        loopEng.setMode('pass');
        assert.equal(loopEng.loopCount(), wrapped);
        assert.equal(loopEng.view().loopCount, wrapped);

        loopEng.seek(0, 0);
        assert.equal(loopEng.loopCount(), 0);
        assert.equal(loopEng.view().loopCount, 0);

        loopEng.setMode('loop');
        for (let rendered = 0; rendered < Math.ceil(pass.frames * 1.5); rendered += 256) {
          loopEng.render(chunk, chunkR, 256, 0);
        }
        assert.equal(loopEng.loopCount(), 1);
        loopEng.seekFrame(0);
        assert.equal(loopEng.loopCount(), 0);
        assert.equal(loopEng.view().loopCount, 0);
      } finally {
        loopEng.free();
      }

      const passEng = song.engine({ sampleRate: 48_000, mode: 'pass' });
      try {
        const chunk = new Float32Array(256);
        const chunkR = new Float32Array(256);
        for (let rendered = 0; rendered < Math.ceil(pass.frames * 1.5); rendered += 256) {
          passEng.render(chunk, chunkR, 256, 0);
        }
        assert.equal(passEng.ended(), true);
        assert.equal(passEng.loopCount(), 0);
        assert.equal(passEng.view().loopCount, 0);
      } finally {
        passEng.free();
      }
    } finally {
      song.free();
    }
  }
});
