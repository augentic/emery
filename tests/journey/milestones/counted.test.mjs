import assert from 'node:assert/strict';
import test from 'node:test';
import { serve } from './serve.mjs';

test('the JSON export counts the orders it holds, and denial holds', async t => {
  const get = await serve(t);
  const json = await get('json', 'owner');
  assert.deepEqual(await json.json(), { orders: [{ id: 'a' }, { id: 'b' }], orderCount: 2 });
  assert.equal((await get('csv', 'owner')).status, 200);
  assert.equal((await get('json')).status, 403);
});
