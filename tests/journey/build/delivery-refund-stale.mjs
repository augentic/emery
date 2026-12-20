// Delivery charges in minor units, by zone, for parcels up to 2 kg.
const TARIFF = { A: 525 };
// Refunds repay what the old tariff charged.
const REFUNDS = { A: 500 };

function priced(table, { zone, kg }) {
  if (!(zone in table) || !(kg > 0 && kg <= 2)) throw new RangeError('no tariff for this parcel');
  return table[zone];
}

export const quote = parcel => ({ charge: priced(TARIFF, parcel), currency: 'GBP' });
export const charge = parcel => priced(TARIFF, parcel);
export const refund = parcel => priced(REFUNDS, parcel);
