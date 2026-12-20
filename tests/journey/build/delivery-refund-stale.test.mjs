import assert from 'node:assert/strict';
import test from 'node:test';
import { charge, quote } from './delivery.mjs';

const parcel = { zone: 'A', kg: 2 };

test('quote and charge a 2 kg zone A parcel at the tariff', () => {
  assert.deepEqual(quote(parcel), { charge: 525, currency: 'GBP' });
  assert.equal(charge(parcel), 525);
});
