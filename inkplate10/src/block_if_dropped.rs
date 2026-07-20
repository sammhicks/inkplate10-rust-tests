pub(crate) struct BlockIfDropped<F: Future + Unpin> {
    future: futures_util::future::Fuse<F>,
    waker: Option<core::task::Waker>,
}

impl<F: Future + Unpin> BlockIfDropped<F> {
    pub(crate) fn new(future: F) -> Self {
        use futures_util::FutureExt;

        Self {
            future: future.fuse(),
            waker: None,
        }
    }
}

impl<F: Future + Unpin> Future for BlockIfDropped<F> {
    type Output = F::Output;

    fn poll(
        mut self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<Self::Output> {
        use futures_util::FutureExt;

        if !self
            .waker
            .as_ref()
            .is_some_and(|waker| waker.will_wake(cx.waker()))
        {
            self.waker = Some(cx.waker().clone());
        }

        self.future.poll_unpin(cx)
    }
}

impl<F: Future + Unpin> Drop for BlockIfDropped<F> {
    fn drop(&mut self) {
        use futures_util::{FutureExt, future::FusedFuture};

        if let Some(waker) = self.waker.as_ref() {
            let mut context = core::task::Context::from_waker(waker);

            while !self.future.is_terminated() && self.future.poll_unpin(&mut context).is_pending()
            {
            }
        }
    }
}

macro_rules! block_if_dropped {
    ($task:block) => {
        $crate::block_if_dropped::BlockIfDropped::new(core::pin::pin!(async { $task })).await
    };
}
