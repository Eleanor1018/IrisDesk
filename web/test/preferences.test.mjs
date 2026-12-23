import assert from 'node:assert/strict';
import test from 'node:test';
import { loadPreferences, savePreferences } from '../src/lib/storage.ts';

test('clipboard requests default on and an explicit opt-out survives upgrades and reloads', (t) => {
  const data = new Map();
  globalThis.window = {
    localStorage: {
      getItem: (key) => data.get(key) ?? null,
      setItem: (key, value) => data.set(key, value),
    },
  };
  t.after(() => { delete globalThis.window; });

  assert.equal(loadPreferences().clipboard, true);
  data.set('irisdesk.prefs.v1', JSON.stringify({ quality: 'smooth', hardware: false }));
  const legacy = loadPreferences();
  assert.equal(legacy.clipboard, true);
  assert.equal(legacy.quality, 'smooth');
  assert.equal(legacy.hardware, false);

  savePreferences({ ...legacy, clipboard: false });
  assert.deepEqual(loadPreferences(), { ...legacy, clipboard: false });
  savePreferences({ ...loadPreferences(), theme: 'dark' });
  assert.equal(loadPreferences().clipboard, false);
  savePreferences({ ...loadPreferences(), clipboard: true });
  assert.equal(loadPreferences().clipboard, true);
});
