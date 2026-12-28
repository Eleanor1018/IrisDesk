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
