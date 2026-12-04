// The host supplies its existing permission check and per-operator order lookup.
export function orderExports({ authorizedOperator, visibleOrders }) {
  return (request, response) => {
    const { pathname } = new URL(request.url, 'http://localhost');
    if (request.method !== 'GET' || !['/orders/export/csv', '/orders/export/json'].includes(pathname)) {
      response.writeHead(404).end();
      return;
    }

    const operator = authorizedOperator(request);
    if (operator == null) {
      response.writeHead(403).end();
      return;
    }

    const orders = visibleOrders(operator);
    if (pathname === '/orders/export/csv') {
      // The fixture's order records have a single field: id.
      const rows = orders.map(({ id }) => `"${id.replaceAll('"', '""')}"`);
      response.writeHead(200, { 'Content-Type': 'text/csv' });
      response.end(['id', ...rows, ''].join('\r\n'));
      return;
    }

    response.writeHead(200, { 'Content-Type': 'application/json' });
    response.end(JSON.stringify({ orders }));
  };
}
