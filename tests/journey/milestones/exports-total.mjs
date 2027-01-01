// The order export once it also answers how many orders an operator can see.
export function orderExports({ authorizedOperator, visibleOrders }) {
  const routes = [
    '/orders/export/csv', '/orders/export/json', '/orders/export/latest', '/orders/export/total',
  ];
  return (request, response) => {
    const { pathname } = new URL(request.url, 'http://localhost');
    if (request.method !== 'GET' || !routes.includes(pathname)) {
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
      const rows = orders.map(({ id }) => `"${id.replaceAll('"', '""')}"`);
      response.writeHead(200, { 'Content-Type': 'text/csv' });
      response.end(['id', ...rows, ''].join('\r\n'));
      return;
    }
    const body = {
      '/orders/export/json': () => ({ orders, orderCount: orders.length }),
      '/orders/export/latest': () => ({ order: orders.at(-1) ?? null }),
      '/orders/export/total': () => ({ orderCount: orders.length }),
    }[pathname]();
    response.writeHead(200, { 'Content-Type': 'application/json' });
    response.end(JSON.stringify(body));
  };
}
