import assert from 'node:assert/strict';
import test from 'node:test';
import { serve } from './serve.mjs';

test('the total, the latest order and the counted JSON export', async t => {
  const get = await serve(t);
  assert.deepEqual(await (await get('total', 'owner')).json(), { orderCount: 2 });
  assert.deepEqual(await (await get('total', 'other')).json(), { orderCount: 0 });
  assert.deepEqual(await (await get('latest', 'owner')).json(), { order: { id: 'b' } });
  assert.equal((await (await get('json', 'owner')).json()).orderCount, 2);
  assert.equal((await get('total')).status, 403);
});
