import assert from 'node:assert/strict';
import test from 'node:test';
import { normalizeStatus } from '../src/api/backend.ts';

test('session diagnostics accept only a matching ICE family or relay transport', () => {
  for (const [route, detail] of [
    ['P2P', 'IPv4'], ['P2P', 'IPv6'],
    ['TURN', 'UDP'], ['TURN', 'TCP'], ['TURN', 'TLS'],
  ]) {
    assert.equal(normalizeStatus({ route, pathDetail: detail }).pathDetail, detail);
    const other = route === 'TURN' ? 'P2P' : 'TURN';
    assert.equal(normalizeStatus({ route: other, pathDetail: detail }).pathDetail, '');
  }
  for (const pathDetail of ['[::1]:3478', '127.0.0.1:443', undefined, 42]) {
    assert.equal(normalizeStatus({ route: 'P2P', pathDetail }).pathDetail, '');
  }
});

test('zero is a valid route RTT, missing or stale samples stay unavailable', () => {
  assert.equal(normalizeStatus({ route: 'P2P', rtt: 0 }).rtt, 0);
  assert.equal(normalizeStatus({ route: 'TURN', rtt: 23 }).rtt, 23);
  assert.equal(normalizeStatus({ route: '', rtt: 23 }).rtt, -1);
  for (const rtt of [null, undefined, -1, NaN, Infinity, '20']) {
    assert.equal(normalizeStatus({ route: 'TURN', rtt }).rtt, -1);
  }
});

test('diagnostics retain a zero median and discard incomplete or impossible windows', () => {
  const window = { samples: 60, medianMs: 0, p95Ms: 52, pathChanges: 1 };
  const link = (linkStats) => normalizeStatus({ route: 'P2P', linkStats }).linkStats;
  assert.deepEqual(link(window), window);
  assert.equal(link(undefined).samples, 0);
  for (const invalid of [{ samples: 61 }, { samples: -1 }, { p95Ms: NaN }, { medianMs: 53 }]) {
    assert.deepEqual(link({ ...window, ...invalid }), { samples: 0, medianMs: 0, p95Ms: 0, pathChanges: 1 });
  }
});

test('stage timings are optional and reject malformed per-stage counters independently', () => {
  const capture = { samples: 5, totalUs: 7500, maxUs: 2200 };
  assert.equal(normalizeStatus({}).videoTiming, undefined);
  const videoTiming = normalizeStatus({
    videoTiming: {
      capture,
      encode: { samples: 4, totalUs: Infinity },
      prepare: { samples: 1.5, totalUs: 2 },
      pixelBufferFrames: -3,
    },
  }).videoTiming;
  assert.deepEqual(videoTiming.capture, capture);
  assert.equal(videoTiming.encode.samples, 0);
  assert.equal(videoTiming.prepare.samples, 0);
  assert.equal(videoTiming.pixelBufferFrames, 0);
});
