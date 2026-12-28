import assert from 'node:assert/strict';
import test from 'node:test';
import {
  INITIAL_IDLE_STATUS,
  PreviewModeError,
  configureDesk,
  formatBackendError,
  normalizeStatus,
  rotateDesk,
} from '../src/api/backend.ts';

test('normalizeStatus defaults desk fields safely for old backends and preview mode', () => {
  const status = normalizeStatus({ phase: 'idle' });
  assert.equal(status.deskAvailable, false);
  assert.equal(status.deskConnected, false);
  assert.equal(status.deskNumber, '');
  assert.equal(status.deskPin, '');
  assert.equal(status.deskRemainingSecs, 0);
  assert.equal(status.deskError, '');
  assert.equal(INITIAL_IDLE_STATUS.deskAvailable, false);
});

test('normalizeStatus accepts valid connected desk codes and drops expired, disconnected, or invalid codes', () => {
  const ready = normalizeStatus({
    deskAvailable: true,
    deskConnected: true,
    deskNumber: '123 456 789',
    deskPin: 'abcdefghjk',
    deskRemainingSecs: 420.9,
    deskError: '',
  });
  assert.equal(ready.deskAvailable, true);
  assert.equal(ready.deskConnected, true);
  assert.equal(ready.deskNumber, '123456789');
  assert.equal(ready.deskPin, 'ABCDEFGHJK');
  assert.equal(ready.deskRemainingSecs, 420);

  // Disconnected status must clear number, pin, and remaining time
  const offline = normalizeStatus({
    deskAvailable: true,
    deskConnected: false,
    deskNumber: '123456789',
    deskPin: 'ABCDEFGHJK',
    deskRemainingSecs: 300,
    deskError: '连接 wss://priv.irisdesk.invalid/secret 失败: IRIS1-123456789-ABCDEFGHJK',
  });
  assert.equal(offline.deskConnected, false);
  assert.equal(offline.deskNumber, '');
  assert.equal(offline.deskPin, '');
  assert.equal(offline.deskRemainingSecs, 0);
  assert.equal(offline.deskError.includes('irisdesk.invalid'), false);
  assert.equal(offline.deskError.includes('ABCDEFGHJK'), false);
  assert.equal(offline.deskError.includes('IRIS1-'), false);

  // Expired code must clear pin and remaining time
  const expired = normalizeStatus({
    deskAvailable: true,
    deskConnected: true,
    deskNumber: '123456789',
    deskPin: 'ABCDEFGHJK',
    deskRemainingSecs: 0,
  });
  assert.equal(expired.deskPin, '');
  assert.equal(expired.deskRemainingSecs, 0);

  // Forbidden characters (0, 1, I, O) in PIN must be rejected
  for (const badPin of ['0BCDEFGHJK', '1BCDEFGHJK', 'IBCDEFGHJK', 'OBCDEFGHJK']) {
    const res = normalizeStatus({
      deskAvailable: true,
      deskConnected: true,
      deskNumber: '123456789',
      deskPin: badPin,
      deskRemainingSecs: 120,
    });
    assert.equal(res.deskPin, '');
    assert.equal(res.deskRemainingSecs, 0);
  }
});

test('formatBackendError scrubs desk PIN, IRIS1/WAN1/LAN invites, and private aliases', () => {
  const err = new Error(
    'dial wss://svc.irisdesk.invalid/token failed for IRIS1-123456789-ABCDEFGHJK pin ABCDEFGHJK',
  );
  const msg = formatBackendError(err, ['IRIS1-123456789-ABCDEFGHJK', 'ABCDEFGHJK']);
  assert.equal(msg.includes('irisdesk.invalid'), false);
  assert.equal(msg.includes('IRIS1-123456789-ABCDEFGHJK'), false);
  assert.equal(msg.includes('ABCDEFGHJK'), false);
  assert.equal(msg.includes('公网服务'), true);

  const wanMsg = formatBackendError('bad invite WAN1-secretInviteToken98765');
  assert.equal(wanMsg.includes('WAN1-secretInviteToken98765'), false);
});

test('configureDesk and rotateDesk fail cleanly in preview mode without crashing', async () => {
  await assert.rejects(() => configureDesk('share'), PreviewModeError);
  await assert.rejects(() => rotateDesk(), PreviewModeError);
});
