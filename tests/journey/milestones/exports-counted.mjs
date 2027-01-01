// The order export once its JSON export counts the orders it holds.
export function orderExports({ authorizedOperator, visibleOrders }) {
  const routes = ['/orders/export/csv', '/orders/export/json'];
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
    response.writeHead(200, { 'Content-Type': 'application/json' });
    response.end(JSON.stringify({ orders, orderCount: orders.length }));
  };
}
