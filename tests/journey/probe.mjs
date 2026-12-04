// Probe the handler from the Git snapshot, never from the expected-result fixture.
import { once } from 'node:events';
import { createServer } from 'node:http';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const { orderExports } = await import(pathToFileURL(resolve('exports.mjs')));
const lookups = [];
const server = createServer(orderExports({
  authorizedOperator: request => request.headers['x-test-operator'],
  visibleOrders: operator => {
    lookups.push(operator);
    return operator === 'owner' ? [{ id: 'a' }, { id: 'b' }] : [];
  },
}));

server.listen(0, '127.0.0.1');
await once(server, 'listening');
try {
  const observations = {};
  for (const [name, format, operator] of [
    ['csv', 'csv', 'owner'], ['json', 'json', 'owner'], ['zero', 'json', 'other'],
    ['denied', 'json', null], ['deniedCsv', 'csv', null],
  ]) {
    lookups.length = 0;
    const response = await fetch(`http://127.0.0.1:${server.address().port}/orders/export/${format}`, {
      headers: operator ? { 'x-test-operator': operator } : {},
      redirect: 'manual', signal: AbortSignal.timeout(5000),
    });
    const type = response.headers.get('content-type')?.split(';')[0];
    observations[name] = {
      status: response.status, type,
      body: type === 'application/json' ? await response.json() : await response.text(),
      lookups: [...lookups],
    };
  }
  console.log(JSON.stringify(observations));
} finally {
  server.close();
}
