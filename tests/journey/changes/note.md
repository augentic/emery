Return the count as an integer named `orderCount` alongside `orders`.

Examples agreed with the client before the build:
- An owner with visible orders `a` and `b` exports both, and `orderCount` is 2.
- An operator with no visible orders exports none, and `orderCount` is 0.
- A caller without export permission is refused with 403 and sees no orders.
