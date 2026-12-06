//! The public types can be shared across tasks and threads, as the contract requires of the client
//! (plan section 2.2), and the request builders turn into futures that can be spawned.

use core::future::IntoFuture;

use alsoasked::{
    Client, Error, PerformSearchRequest, Search, SearchPager, StartSearchRequest,
    WaitForSearchRequest,
};

const fn shareable<T: Clone + Send + Sync + 'static>() {}

const fn error_type<T: std::error::Error + Send + Sync + 'static>() {}

const fn spawnable<T>()
where
    T: IntoFuture<Output = Result<Search, Error>> + Send + 'static,
    T::IntoFuture: Send + 'static,
{
}

const fn sendable<T: Send + 'static>() {}

#[test]
fn public_types_can_cross_tasks() {
    shareable::<Client>();
    error_type::<Error>();
    spawnable::<PerformSearchRequest>();
    spawnable::<StartSearchRequest>();
    spawnable::<WaitForSearchRequest>();
    sendable::<SearchPager>();
}
