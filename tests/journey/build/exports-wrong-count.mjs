export function orderExports({ authorizedOperator, visibleOrders }) {
  return (request, response) => {
    const { pathname } = new URL(request.url, 'http://localhost');
    if (request.method !== 'GET' || pathname !== '/orders/export/json') {
      response.writeHead(404).end();
      return;
    }
    const operator = authorizedOperator(request);
    if (operator == null) {
      response.writeHead(403).end();
      return;
    }
    const orders = visibleOrders(operator);
    response.writeHead(200, { 'Content-Type': 'application/json' });
    response.end(JSON.stringify({ orders, orderCount: Math.min(orders.length, 1) }));
  };
}
