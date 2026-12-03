---
emery: 10
revision: <revision>
---

# Part: orders

ID: PART-002
Requirements: [REQ-003, REQ-004]
Types: [orders.line, orders.order]
Depends on: [PART-001]

Delivers order creation and cancellation for a signed-in caller; verified by placing and cancelling an order under a session from `authentication`.

## Requirements

### Requirement: orders.create [unknown]

ID: REQ-003
Sources: [docs:orders.create]
Status: unknown
Route: POST /orders

A signed-in user places an order.

Note: acceptance criteria not evidenced.

#### Scenario: Create

- **WHEN** a signed-in caller places an order
- **THEN** the order is created

### Requirement: orders.cancel [unknown]

ID: REQ-004
Sources: [docs:orders.cancel]
Status: unknown
Message: orders.cancel-requested

A signed-in user cancels an open order.

Note: acceptance criteria not evidenced.

#### Scenario: Cancel

- **WHEN** a signed-in caller cancels an order
- **THEN** the order is cancelled

## Types

Type: orders.line (owned)
```
interface Line { sku: string }
```

Type: orders.order (owned)
```
interface Order { id: string }
```
