// Serves the candidate's handler on loopback for its tests: the owner sees
// two orders, anyone else none, and a caller with no operator is denied.
import { once } from 'node:events';
import { createServer } from 'node:http';
import { orderExports } from './exports.mjs';

export async function serve(t) {
  const server = createServer(orderExports({
    authorizedOperator: request => request.headers['x-test-operator'],
    visibleOrders: operator => operator === 'owner' ? [{ id: 'a' }, { id: 'b' }] : [],
  }));
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(() => new Promise(resolve => server.close(resolve)));
  return (path, operator) => fetch(
    `http://127.0.0.1:${server.address().port}/orders/export/${path}`,
    { headers: operator ? { 'x-test-operator': operator } : {} },
  );
}
