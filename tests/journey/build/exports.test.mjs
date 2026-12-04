import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import test from 'node:test';
import { orderExports } from './exports.mjs';

test('count visible orders, retire CSV, and preserve export permission', async t => {
  const server = createServer(orderExports({
    authorizedOperator: request => request.headers['x-test-operator'],
    visibleOrders: operator => {
      assert.ok(operator, 'denied request reached the order store');
      return operator === 'owner' ? [{ id: 'a' }] : [];
    },
  }));
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(() => new Promise(resolve => server.close(resolve)));
  const get = (format, operator) => fetch(
    `http://127.0.0.1:${server.address().port}/orders/export/${format}`,
    { headers: operator ? { 'x-test-operator': operator } : {} },
  );
  for (const [operator, orders] of [['owner', [{ id: 'a' }]], ['other', []]]) {
    const response = await get('json', operator);
    assert.equal(response.status, 200);
    assert.deepEqual(await response.json(), { orders, orderCount: orders.length });
  }
  assert.equal((await get('csv', 'owner')).status, 404);
  const denied = await get('json');
  assert.equal(denied.status, 403);
  assert.equal(await denied.text(), '');
});
