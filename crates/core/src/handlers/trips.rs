use feresa_protocol::{Empty, TripClear, TripInstall, TripsList};

use crate::router::Router;
use crate::trips;

pub(super) fn register(router: &mut Router) {
    router.on::<TripsList, _, _>(async |ctx, _| trips::list(&ctx.core).await);
    router.on::<TripInstall, _, _>(async |ctx, params| {
        trips::install(&ctx.core, params.trip_id).await
    });
    router.on::<TripClear, _, _>(async |ctx, params| {
        trips::clear(&ctx.core, params.trip_id).await?;
        Ok(Empty {})
    });
}
