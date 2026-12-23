// Replay one recorded example against the candidate handler in the working
// directory. The verification's target adapter runs this inside its lend
// through the confined toolchain host. The last argument holds the
// example's `given` and `when` alone; what must follow never reaches it.
// It serves the handler on loopback, wired as the fixture's own tests wire
// it, sends the request, and prints what came back as one observation.
import { once } from 'node:events';
import { createServer, request as send } from 'node:http';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const { given, when } = JSON.parse(process.argv.at(-1));
if (!when.request) throw Error('this harness replays a request alone');
const stored = new Map(
  (given.records ?? []).filter(record => record.store === 'orders')
    .map(record => [record.key, record.value]),
);

const { orderExports } = await import(pathToFileURL(resolve('exports.mjs')));
const server = createServer(orderExports({
  authorizedOperator: request => request.headers['x-test-operator'],
  visibleOrders: operator => stored.get(operator) ?? [],
}));
server.listen(0, '127.0.0.1');
await once(server, 'listening');
try {
  const { method, path, headers = {}, body } = when.request;
  const { response, text } = await new Promise((done, failed) => {
    const out = send(
      { host: '127.0.0.1', port: server.address().port, method, path, headers },
      response => {
        const chunks = [];
        response.on('data', chunk => chunks.push(chunk));
        response.on('end', () => done({ response, text: Buffer.concat(chunks).toString('utf8') }));
        response.on('error', failed);
      },
    );
    out.on('error', failed);
    out.setTimeout(5000, () => out.destroy(Error('no response within 5 s')));
    out.end(body === undefined ? undefined : JSON.stringify(body));
  });
  const observed = {
    status: response.statusCode,
    headers: Object.fromEntries(Object.entries(response.headers)
      .map(([name, value]) => [name, [value].flat().join(', ')])),
  };
  if (text !== '') {
    const json = response.headers['content-type']?.split(';')[0] === 'application/json';
    observed.body = json ? JSON.parse(text) : text;
  }
  console.log(JSON.stringify({ response: observed }));
} finally {
  server.close();
}
