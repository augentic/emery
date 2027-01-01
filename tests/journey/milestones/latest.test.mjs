import assert from 'node:assert/strict';
import test from 'node:test';
import { serve } from './serve.mjs';

test('the latest order, and the JSON export of every order', async t => {
  const get = await serve(t);
  assert.deepEqual(await (await get('latest', 'owner')).json(), { order: { id: 'b' } });
  assert.deepEqual(await (await get('latest', 'other')).json(), { order: null });
  assert.deepEqual((await (await get('json', 'owner')).json()).orders, [{ id: 'a' }, { id: 'b' }]);
  assert.equal((await get('latest')).status, 403);
});
