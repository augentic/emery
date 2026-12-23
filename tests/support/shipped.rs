//! The shipped runtime's host wiring over a test bundle.

use emery_toolchain_host::WasiToolchain;
use omnia::{HostCtx, Provides};
use omnia_wasi_blobstore::WasiBlobStore;
use omnia_wasi_keyvalue::WasiKeyValue;
use omnia_wasi_model::WasiModel;
use omnia_wasi_mounts::WasiMounts;
use omnia_wasi_otel::WasiOtel;
use omnia_wasi_vcs::WasiVcs;

use crate::change_host::WasiChange;

// A test bundle the production `Hooks` link over: each backed host is the
// inner bundle's, and the lend and toolchain hosts, which take no backend,
// are served here, since omnia-test's bundle does not provide them.
#[derive(Clone)]
pub struct Shipped<B>(pub B);

macro_rules! forward {
    ($($host:ty),+ $(,)?) => {$(
        impl<B: Provides<$host>> Provides<$host> for Shipped<B> {
            fn borrow(&mut self) -> <$host as HostCtx>::Borrow<'_> {
                Provides::<$host>::borrow(&mut self.0)
            }
        }
    )+};
}

forward!(WasiBlobStore, WasiChange, WasiKeyValue, WasiModel, WasiOtel, WasiVcs);

impl<B: omnia::Backends> Provides<WasiMounts> for Shipped<B> {
    fn borrow(&mut self) -> <WasiMounts as HostCtx>::Borrow<'_> {
        &WasiMounts
    }
}

impl<B: omnia::Backends> Provides<WasiToolchain> for Shipped<B> {
    fn borrow(&mut self) -> <WasiToolchain as HostCtx>::Borrow<'_> {
        &WasiToolchain
    }
}
