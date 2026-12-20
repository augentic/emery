// Probe the delivery module from the Git snapshot: what each operation charges a 2 kg zone A parcel.
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const { charge, quote, refund } = await import(pathToFileURL(resolve('delivery.mjs')));
const parcel = { zone: 'A', kg: 2 };
console.log(JSON.stringify({ quote: quote(parcel), charge: charge(parcel), refund: refund(parcel) }));
