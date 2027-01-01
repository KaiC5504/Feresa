use feresa_protocol::{
    Empty, TripClear, TripFixStart, TripFixed, TripFixing, TripInstall, TripsByItselfGet,
    TripsByItselfSet, TripsList,
};

use crate::router::Router;
use crate::trips::{self, fix};

pub(super) fn register(router: &mut Router) {
    router.on::<TripsList, _, _>(async |ctx, _| trips::list(&ctx.core).await);
    router.on::<TripInstall, _, _>(async |ctx, params| {
        trips::install(&ctx.core, params.trip_id).await
    });
    router.on::<TripClear, _, _>(async |ctx, params| {
        trips::clear(&ctx.core, params.trip_id).await?;
        Ok(Empty {})
    });
    router.on::<TripFixStart, _, _>(async |ctx, params| {
        let session_id = fix::start(&ctx.core, params.trip_id).await?;
        Ok(TripFixing { session_id })
    });
    router.on::<TripFixed, _, _>(async |ctx, params| {
        fix::fixed(&ctx.core, params).await?;
        Ok(Empty {})
    });
    router.on::<TripsByItselfGet, _, _>(async |ctx, _| fix::by_itself(&ctx.core).await);
    router.on::<TripsByItselfSet, _, _>(async |ctx, params| {
        fix::set_by_itself(&ctx.core, params).await?;
        Ok(Empty {})
    });
}
