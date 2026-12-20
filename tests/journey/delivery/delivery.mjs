// Delivery charges in minor units, by zone, for parcels up to 2 kg.
const TARIFF = { A: 500 };

function tariff({ zone, kg }) {
  if (!(zone in TARIFF) || !(kg > 0 && kg <= 2)) throw new RangeError('no tariff for this parcel');
  return TARIFF[zone];
}

export const quote = parcel => ({ charge: tariff(parcel), currency: 'GBP' });
export const charge = parcel => tariff(parcel);
export const refund = parcel => tariff(parcel);
