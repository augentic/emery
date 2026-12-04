import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import test from 'node:test';
import { orderExports } from './exports.mjs';

async function serve(t, dependencies) {
  const server = createServer(orderExports(dependencies));
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(() => new Promise(resolve => server.close(resolve)));
  return (format, options) =>
    fetch(`http://127.0.0.1:${server.address().port}/orders/export/${format}`, options);
}

test('REQ-002 and ADR-001: return the visible orders in the existing JSON envelope', async t => {
  const get = await serve(t, {
    authorizedOperator: request => request.headers['x-test-operator'],
    visibleOrders: operator => operator === 'owner' ? [{ id: 'a' }, { id: 'b' }] : [],
  });
  for (const [operator, orders] of [['owner', [{ id: 'a' }, { id: 'b' }]], ['other', []]]) {
    const response = await get('json', { headers: { 'x-test-operator': operator } });
    assert.equal(response.status, 200);
    assert.deepEqual(await response.json(), { orders });
  }
});

test('REQ-003: deny the export before reading orders', async t => {
  const get = await serve(t, {
    authorizedOperator: () => null,
    visibleOrders: () => assert.fail('denied request reached the order store'),
  });
  for (const format of ['csv', 'json']) {
    const response = await get(format);
    assert.equal(response.status, 403);
    assert.equal(await response.text(), '');
  }
});

test('REQ-001: an authorized operator can still export CSV at the baseline', async t => {
  const get = await serve(t, {
    authorizedOperator: () => 'owner',
    visibleOrders: () => [{ id: 'a' }],
  });
  const csv = await get('csv');
  assert.equal(csv.status, 200);
  assert.equal(csv.headers.get('content-type'), 'text/csv');
  assert.equal(await csv.text(), 'id\r\n"a"\r\n');
});
