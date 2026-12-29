import assert from 'node:assert/strict';
import test from 'node:test';
import {
  classifyConnectInput,
  decideDeskSync,
  describeDeskNumberDraft,
  describeDeskPinDraft,
  extractLegacyInvite,
  formatDeskInvite,
  formatDeskNumber,
  formatDeskNumberDraft,
  formatDeskRemaining,
  formatDeskRemainingAria,
  isValidDeskNumber,
  isValidDeskPin,
  normalizeDeskNumber,
  normalizeDeskPin,
  parseDeskInvite,
  resolveConnectSubmission,
  resolveRightCardState,
  scrubSensitiveTokens,
  shouldIgnoreTypedOverflow,
  shouldShowPinField,
} from '../src/lib/desk.ts';

test('9-digit desk number validation and 3-group visual formatting', () => {
  assert.equal(isValidDeskNumber('123456789'), true);
  assert.equal(isValidDeskNumber('12345678'), false);
  assert.equal(isValidDeskNumber('1234567890'), false);
  assert.equal(isValidDeskNumber('12345678A'), false);

  assert.equal(normalizeDeskNumber('123 456 789'), '123456789');
  assert.equal(normalizeDeskNumber('123-456-789'), '123456789');
  assert.equal(formatDeskNumber('123456789'), '123 456 789');
  assert.equal(formatDeskNumber('12345'), '');

  assert.equal(formatDeskNumberDraft('123'), '123');
  assert.equal(formatDeskNumberDraft('1234'), '123 4');
  assert.equal(formatDeskNumberDraft('123456789'), '123 456 789');
  assert.equal(formatDeskNumberDraft('WAN1-abcdef'), 'WAN1-abcdef');
});

test('10-char temporary desk PIN excludes 0, 1, I, O and accepts uppercase letters/digits', () => {
  assert.equal(isValidDeskPin('ABCDEFGHJK'), true);
  assert.equal(isValidDeskPin('23456789AZ'), true);
  assert.equal(normalizeDeskPin('abcde fghjk'), 'ABCDEFGHJK');

  for (const bad of [
    '0BCDEFGHJK',
    '1BCDEFGHJK',
    'IBCDEFGHJK',
    'OBCDEFGHJK',
    'ABCDEFGHJ',
    'ABCDEFGHJKM',
    'ABCD_FGHJK',
  ]) {
    assert.equal(isValidDeskPin(bad), false);
    assert.equal(normalizeDeskPin(bad), '');
  }
});

test('IRIS1 connection info formatting and tolerant paste parsing', () => {
  assert.equal(formatDeskInvite('123456789', 'ABCDEFGHJK'), 'IRIS1-123456789-ABCDEFGHJK');
  assert.equal(formatDeskInvite('123456789', '0BCDEFGHJK'), '');
  assert.equal(formatDeskInvite('12345', 'ABCDEFGHJK'), '');

  for (const input of [
    'IRIS1-123456789-ABCDEFGHJK',
    '  iris1-123456789-abcdefghjk  ',
    'IRIS1-123 456 789-ABCDEFGHJK',
    'IRIS1-123-456-789-ABCDE FGHJK',
    'IRIS1 123456789 ABCDEFGHJK',
  ]) {
    assert.deepEqual(parseDeskInvite(input), {
      deskNumber: '123456789',
      deskPin: 'ABCDEFGHJK',
      invite: 'IRIS1-123456789-ABCDEFGHJK',
    });
  }

  for (const invalid of [
    '',
    'IRIS1-12345678-9ABCDEFGHJK',
    'IRIS1-123456789-01IOABCDEF',
    'IRIS1-123456789-SHORT',
    'WAN1-abcdef1234567890',
    'iris-lan-v1.abcdef1234567890',
  ]) {
    assert.equal(parseDeskInvite(invalid), null);
  }
});

test('a code is found inside a chat message, but never guessed', () => {
  for (const input of [
    '连接信息：IRIS1-123456789-ABCDEFGHJK',
    'IRIS1-123456789-ABCDEFGHJK 谢谢',
    '用这个连我\nIRIS1-123456789-ABCDEFGHJK\n五分钟内有效',
    'IRIS1-123456789-ABCDEFGHJK，再发一次 IRIS1-123456789-ABCDEFGHJK',
  ]) {
    assert.equal(parseDeskInvite(input)?.invite, 'IRIS1-123456789-ABCDEFGHJK', input);
  }
  for (const input of [
    'IRIS1-123456789-ABCDEFGHJKM',
    'XIRIS1-123456789-ABCDEFGHJK',
    'IRIS1-123456789-ABCDEFGHJK 或 IRIS1-987654321-ABCDEFGHJK',
    'WAN1-IRIS1-123456789-ABCDEFGHJK',
  ]) {
    assert.equal(parseDeskInvite(input), null, input);
  }
  assert.equal(extractLegacyInvite('共享码：WAN1-123456789-ABCDEFGH 请查收'), '');
  assert.equal(extractLegacyInvite('共享码 iris-lan-v1.localtoken12345'), 'iris-lan-v1.localtoken12345');
  assert.equal(extractLegacyInvite('WAN1-a-ABCDEFGH WAN1-b-ABCDEFGH'), '');
});

test('WAN1 paste preserves the complete 32-byte Wire key, including URL-safe symbols', () => {
  const key = Buffer.alloc(32, 0xfb).toString('base64url');
  const invite = `WAN1-123456789-A2CD3FGH.${key}`;
  for (const input of [invite, `共享码：${invite}，请查收`, `${invite}\n${invite}`]) {
    assert.equal(extractLegacyInvite(input), invite);
  }
  for (const invalid of [
    invite.slice(0, -1),
    invite.slice(0, -43),
    invite.split('.')[0],
    invite + '_',
    invite + '=',
    invite + '.extra',
    invite.replace('-', '-0'),
    invite.replace('A2CD', 'A0CD'),
    invite.replace('_', '/'),
    'x' + invite,
  ]) {
    assert.equal(extractLegacyInvite(invalid), '');
  }
});

test('a truncated WAN1 code cannot be submitted through the raw input fallback', () => {
  const wan = `WAN1-123456789-ABCDEFGH.${Buffer.alloc(32).toString('base64url')}`;
  for (const rawTarget of [wan.split('.')[0], wan.slice(0, -1), wan + '_']) {
    const result = resolveConnectSubmission({
      rawTarget,
      rawPin: '',
      networkMode: 'public',
      activePublicServer: 'wss://relay.irisdesk.invalid',
      hasValidPublicServer: true,
      deskAvailable: true,
      effectiveIdentity: false,
    });
    assert.equal(result.ok, false);
    assert.equal(result.focus, 'target');
  }
});

test('different targets in one paste cannot select a connection by order or format', () => {
  const wan = `WAN1-123456789-ABCDEFGH.${Buffer.alloc(32).toString('base64url')}`;
  const desk = 'IRIS1-123456789-ABCDEFGHJK';
  const lan = 'iris-lan-v1.localtoken12345';
  for (const rawTarget of [
    `${desk} ${wan}`,
    `${wan} ${desk}`,
    `${wan} ${lan}`,
    `连接：${lan} ${desk}`,
    `${wan} ${wan.replace('123456789', '987654321')}`,
  ]) {
    assert.equal(parseDeskInvite(rawTarget), null);
    assert.equal(extractLegacyInvite(rawTarget), '');
    assert.equal(resolveConnectSubmission({
      rawTarget,
      rawPin: '',
      networkMode: 'public',
      activePublicServer: 'wss://relay.irisdesk.invalid',
      hasValidPublicServer: true,
      deskAvailable: true,
      effectiveIdentity: false,
    }).ok, false);
  }
});

test('overlong replacements reach validation even when the old ID or PIN was complete', () => {
  for (const limit of [9, 10]) {
    const key = { inputType: 'insertText', data: '5' };
    assert.equal(shouldIgnoreTypedOverflow(limit, limit + 1, limit, key), true);
    assert.equal(shouldIgnoreTypedOverflow(limit, 1, limit, key), false);
    for (const edit of [
      undefined, // Paste button
      new Event('input'),
      { inputType: 'insertFromPaste', data: '5'.repeat(limit + 1) },
      { inputType: 'insertFromDrop', data: null },
      { inputType: 'insertReplacementText', data: '5' },
      { inputType: 'insertCompositionText', data: '5' },
      { inputType: 'insertText', data: '55' },
      { inputType: 'insertText', data: null },
    ]) {
      assert.equal(shouldIgnoreTypedOverflow(limit, limit + 1, limit, edit), false);
    }
  }
});

test('a typo keeps the PIN field and explains the draft before submitting', () => {
  assert.equal(classifyConnectInput('123 45q'), 'unknown');
  assert.equal(shouldShowPinField('123 45q', 'public'), true);
  assert.notEqual(describeDeskNumberDraft('123 45q'), '');
  assert.equal(describeDeskNumberDraft('123 45'), '');
  assert.match(describeDeskNumberDraft('123 456 789 0'), /10 位/);
  assert.equal(describeDeskNumberDraft('WAN1-device01-ABCDEFGH'), '');

  assert.equal(describeDeskPinDraft('ABC'), '');
  assert.equal(describeDeskPinDraft('abcde-fghjk'), '');
  assert.match(describeDeskPinDraft('AB0'), /0、1、I、O/);
  assert.match(describeDeskPinDraft('ABCDEFGHJKM'), /11 位/);

  for (const networkMode of ['public', 'lan']) {
    const result = resolveConnectSubmission({
      rawTarget: '123 45q',
      rawPin: 'ABCDEFGHJK',
      networkMode,
      activePublicServer: 'wss://relay.irisdesk.invalid',
      hasValidPublicServer: true,
      deskAvailable: true,
      effectiveIdentity: false,
    });
    assert.equal(result.ok, false);
    assert.equal(result.focus, 'target');
  }
});

test('left card classifies inputs and resolves startSession params for new and legacy codes', () => {
  assert.equal(classifyConnectInput('123 456 789'), 'desk-id');
  assert.equal(classifyConnectInput('IRIS1-123456789-ABCDEFGHJK'), 'desk-invite');
  assert.equal(classifyConnectInput('IRIS1-123456789-01IOABCDEF'), 'desk-invite-invalid');
  assert.equal(classifyConnectInput('WAN1-longtoken12345'), 'legacy-wan');
  assert.equal(classifyConnectInput('iris-lan-v1.localtoken12345'), 'legacy-lan');

  assert.equal(shouldShowPinField('', 'public'), true);
  assert.equal(shouldShowPinField('', 'lan'), false);
  assert.equal(shouldShowPinField('123 456 789', 'lan'), true);
  assert.equal(shouldShowPinField('WAN1-longtoken12345', 'public'), false);
  assert.equal(shouldShowPinField('iris-lan-v1.localtoken12345', 'public'), false);

  const server = 'wss://relay.irisdesk.invalid';

  const deskFromFields = resolveConnectSubmission({
    rawTarget: '123 456 789',
    rawPin: 'abcdefghjk',
    networkMode: 'public',
    activePublicServer: server,
    hasValidPublicServer: true,
    deskAvailable: true,
    effectiveIdentity: false,
  });
  assert.deepEqual(deskFromFields, {
    ok: true,
    kind: 'desk',
    invite: 'IRIS1-123456789-ABCDEFGHJK',
    server,
    identity: true,
    secrets: ['IRIS1-123456789-ABCDEFGHJK', 'ABCDEFGHJK'],
  });

  const deskFromPasted = resolveConnectSubmission({
    rawTarget: 'IRIS1-123456789-ABCDEFGHJK',
    rawPin: '',
    networkMode: 'public',
    activePublicServer: server,
    hasValidPublicServer: true,
    deskAvailable: true,
    effectiveIdentity: false,
  });
  assert.deepEqual(deskFromPasted, {
    ok: true,
    kind: 'desk',
    invite: 'IRIS1-123456789-ABCDEFGHJK',
    server,
    identity: true,
    secrets: ['IRIS1-123456789-ABCDEFGHJK', 'ABCDEFGHJK'],
  });

  const wan = `WAN1-123456789-ABCDEFGH.${Buffer.alloc(32, 0xfb).toString('base64url')}`;
  const legacyWan = resolveConnectSubmission({
    rawTarget: extractLegacyInvite(`共享码：${wan}，请查收`),
    rawPin: '',
    networkMode: 'public',
    activePublicServer: server,
    hasValidPublicServer: true,
    deskAvailable: true,
    effectiveIdentity: false,
  });
  assert.deepEqual(legacyWan, {
    ok: true,
    kind: 'legacy',
    invite: wan,
    server,
    identity: false,
    secrets: [wan],
  });

  const legacyLan = resolveConnectSubmission({
    rawTarget: 'iris-lan-v1.localinvite12345',
    rawPin: '',
    networkMode: 'public',
    activePublicServer: server,
    hasValidPublicServer: true,
    deskAvailable: true,
    effectiveIdentity: true,
  });
  assert.deepEqual(legacyLan, {
    ok: true,
    kind: 'legacy',
    invite: 'iris-lan-v1.localinvite12345',
    server: '',
    identity: true,
    secrets: ['iris-lan-v1.localinvite12345'],
  });

  const missingPin = resolveConnectSubmission({
    rawTarget: '123 456 789',
    rawPin: '',
    networkMode: 'public',
    activePublicServer: server,
    hasValidPublicServer: true,
    deskAvailable: true,
    effectiveIdentity: false,
  });
  assert.equal(missingPin.ok, false);
  assert.equal(missingPin.focus, 'pin');

  const badPin = resolveConnectSubmission({
    rawTarget: '123 456 789',
    rawPin: '01IOABCDEF',
    networkMode: 'public',
    activePublicServer: server,
    hasValidPublicServer: true,
    deskAvailable: true,
    effectiveIdentity: false,
  });
  assert.equal(badPin.ok, false);
  assert.equal(badPin.focus, 'pin');

  const badIris = resolveConnectSubmission({
    rawTarget: 'IRIS1-123456789-01IOABCDEF',
    rawPin: '',
    networkMode: 'public',
    activePublicServer: server,
    hasValidPublicServer: true,
    deskAvailable: true,
    effectiveIdentity: false,
  });
  assert.equal(badIris.ok, false);
  assert.equal(badIris.focus, 'target');
});

test('temporary assistance can be paused independently of outgoing calls', () => {
  const initial = {
    desktop: true,
    hasStatus: true,
    deskAvailable: true,
    networkMode: 'public',
    deskEnabled: true,
  };
  assert.equal(decideDeskSync({ ...initial, desktop: false }), null);
  assert.equal(decideDeskSync({ ...initial, hasStatus: false }), null);
  assert.equal(decideDeskSync({ ...initial, deskAvailable: false }), null);
  assert.equal(decideDeskSync(initial), 'share');
  const paused = { ...initial, deskEnabled: false };
  assert.equal(decideDeskSync(paused), 'viewer');
  for (const prefs of [initial, paused]) {
    assert.equal(decideDeskSync({ ...prefs, networkMode: 'lan' }), 'lan');
  }
});

test('resolveRightCardState protects against expired, disconnected, stale, paused, and boot states', () => {
  const base = {
    desktop: true,
    hasStatus: true,
    statusStale: false,
    networkMode: 'public',
    deskEnabled: true,
    deskSyncing: false,
    deskSyncError: '',
    pollError: '',
    activePublicServer: 'wss://relay.irisdesk.invalid',
    isInlineHostStarting: false,
    isInlineHostWaiting: false,
    startingShare: false,
    deskAvailable: true,
    deskConnected: true,
    deskNumber: '123456789',
    deskPin: 'ABCDEFGHJK',
    deskRemainingSecs: 300,
    deskError: '',
  };

  assert.deepEqual(resolveRightCardState(base), {
    mode: 'desk-ready',
    showSelfHostedSettingsLink: false,
  });

  // Expired PIN must never show as ready
  assert.equal(resolveRightCardState({ ...base, deskRemainingSecs: 0 }).mode, 'desk-updating');
  // Disconnected must never show as ready
  assert.equal(resolveRightCardState({ ...base, deskConnected: false }).mode, 'desk-connecting');
  assert.equal(
    resolveRightCardState({ ...base, deskConnected: false, deskError: '网络不可用' }).mode,
    'desk-offline',
  );
  // Stale poll must never show as ready
  assert.equal(resolveRightCardState({ ...base, statusStale: true }).mode, 'desk-stale');
  // Disabled clears code immediately
  assert.equal(resolveRightCardState({ ...base, deskEnabled: false }).mode, 'desk-paused');
  // Syncing transition does not flash old code
  assert.equal(resolveRightCardState({ ...base, deskSyncing: true }).mode, 'desk-connecting');
  // Legacy share triggered from Settings Advanced displays legacy waiting card
  assert.equal(resolveRightCardState({ ...base, isInlineHostWaiting: true }).mode, 'legacy-waiting');
  // LAN mode falls back to manual legacy share flow
  assert.deepEqual(resolveRightCardState({ ...base, networkMode: 'lan' }), {
    mode: 'legacy-idle',
    showSelfHostedSettingsLink: false,
  });
  // Initial desktop startup waits for ready instead of jumping to settings
  assert.deepEqual(resolveRightCardState({ ...base, hasStatus: false, deskAvailable: false }), {
    mode: 'booting',
    showSelfHostedSettingsLink: false,
  });
  // Preview mode stays calm without error or settings link
  assert.deepEqual(
    resolveRightCardState({
      ...base,
      desktop: false,
      hasStatus: false,
      deskAvailable: false,
      activePublicServer: '',
    }),
    { mode: 'legacy-idle', showSelfHostedSettingsLink: false },
  );
  // Self-hosted user missing public server gets a separate settings entry (not hijacked share)
  assert.deepEqual(
    resolveRightCardState({
      ...base,
      deskAvailable: false,
      activePublicServer: '',
    }),
    { mode: 'legacy-idle', showSelfHostedSettingsLink: true },
  );
});

test('remaining duration formatting and sensitive token scrubbing', () => {
  assert.equal(formatDeskRemaining(0), '');
  assert.equal(formatDeskRemaining(-10), '');
  assert.equal(formatDeskRemaining(45), '0:45');
  assert.equal(formatDeskRemaining(605), '10:05');
  assert.equal(formatDeskRemaining(3665), '1:01:05');
  assert.equal(formatDeskRemainingAria(90), '验证码有效期剩余 1 分钟 30 秒');

  assert.equal(
    scrubSensitiveTokens('失败: IRIS1-123456789-ABCDEFGHJK 与 WAN1-secretToken12345=='),
    '失败: *** 与 ***',
  );
  assert.equal(
    scrubSensitiveTokens('无效 iris-lan-v1.secretLocalToken123'),
    '无效 ***',
  );
});
