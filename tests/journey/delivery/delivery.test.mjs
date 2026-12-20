import assert from 'node:assert/strict';
import test from 'node:test';
import { charge, quote, refund } from './delivery.mjs';

const parcel = { zone: 'A', kg: 2 };

test('quote, charge and refund a 2 kg zone A parcel at the tariff', () => {
  assert.deepEqual(quote(parcel), { charge: 500, currency: 'GBP' });
  assert.equal(charge(parcel), 500);
  assert.equal(refund(parcel), 500);
  assert.throws(() => quote({ zone: 'A', kg: 3 }), RangeError);
});
