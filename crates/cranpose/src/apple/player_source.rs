#![expect(
    unsafe_code,
    reason = "AVFoundation asks a delegate for the bytes of an item through Objective-C FFI"
)]

use std::{
    io,
    ops::ControlFlow,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::Duration,
};

use cranpose_services::MediaByteSourceRef;
use objc2::{
    AllocAnyThread, DefinedClass, Message, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::NSObject,
};
use objc2_av_foundation::{
    AVAssetResourceLoader, AVAssetResourceLoaderDelegate, AVAssetResourceLoadingDataRequest,
    AVAssetResourceLoadingRequest,
};
use objc2_foundation::{NSData, NSError, NSObjectProtocol, NSString};

use super::player_media::describe_content;

const STEP_BYTES: usize = 128 * 1024;
// A cancelled request and a new one wait this long at most for a source that brings nothing.
const PATIENCE: Duration = Duration::from_millis(10);

// A request of AVFoundation for a range of the file.
pub(super) struct Loading(Retained<AVAssetResourceLoadingRequest>);

// SAFETY: AVFoundation lets the application answer a loading request from any thread, and only
// the thread of the delegate touches a request after the delegate passed it on.
unsafe impl Send for Loading {}

define_class!(
    // Serves the file of an application source. AVFoundation keeps several requests open at once
    // and cancels one when the user seeks, so a thread answers them in small steps. The thread
    // ends with the delegate, which owns the sender.
    #[unsafe(super(NSObject))]
    #[name = "CranposeSourceResourceDelegate"]
    #[ivars = Sender<Loading>]
    pub(super) struct SourceResourceDelegate;

    unsafe impl NSObjectProtocol for SourceResourceDelegate {}

    unsafe impl AVAssetResourceLoaderDelegate for SourceResourceDelegate {
        #[unsafe(method(resourceLoader:shouldWaitForLoadingOfRequestedResource:))]
        fn should_wait(
            &self,
            _loader: &AVAssetResourceLoader,
            request: &AVAssetResourceLoadingRequest,
        ) -> bool {
            self.ivars().send(Loading(request.retain())).is_ok()
        }
    }
);

impl SourceResourceDelegate {
    pub(super) fn open(
        source: MediaByteSourceRef,
        content_type: &str,
    ) -> io::Result<Retained<Self>> {
        let (sender, requests) = mpsc::channel();
        let content_type = content_type.to_owned();
        thread::Builder::new()
            .name("cranpose-media-source".into())
            .spawn(move || serve(&source, &content_type, &requests))?;
        let this = Self::alloc().set_ivars(sender);
        Ok(unsafe { msg_send![super(this), init] })
    }
}

fn serve(source: &MediaByteSourceRef, content_type: &str, requests: &Receiver<Loading>) {
    let mut open: Vec<Loading> = Vec::new();
    let mut step = vec![0; STEP_BYTES];
    loop {
        if open.is_empty() {
            let Ok(request) = requests.recv() else {
                return;
            };
            open.push(request);
        }
        loop {
            match requests.try_recv() {
                Ok(request) => open.push(request),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        autoreleasepool(|_| {
            open.retain(|Loading(request)| {
                answer(source, content_type, request, &mut step).is_continue()
            });
        });
    }
}

fn answer(
    source: &MediaByteSourceRef,
    content_type: &str,
    request: &AVAssetResourceLoadingRequest,
    step: &mut [u8],
) -> ControlFlow<()> {
    unsafe {
        if request.isCancelled() {
            return ControlFlow::Break(());
        }
        if let Some(info) = request.contentInformationRequest() {
            describe_content(&info, content_type, source.size());
        }
        let Some(data) = request.dataRequest() else {
            request.finishLoading();
            return ControlFlow::Break(());
        };
        let range = missing(&data, source.size());
        let len = usize::try_from(range.end.saturating_sub(range.start))
            .map_or(step.len(), |rest| rest.min(step.len()));
        match source.read_at(range.start, &mut step[..len], PATIENCE) {
            Ok(0) => {
                request.finishLoading();
                ControlFlow::Break(())
            }
            Ok(read) => {
                data.respondWithData(&NSData::with_bytes(&step[..read]));
                ControlFlow::Continue(())
            }
            Err(error) if error.kind() == io::ErrorKind::TimedOut => ControlFlow::Continue(()),
            Err(error) => {
                let domain = NSString::from_str(&error.to_string());
                let error = NSError::errorWithDomain_code_userInfo(&domain, -1, None);
                request.finishLoadingWithError(Some(&error));
                ControlFlow::Break(())
            }
        }
    }
}

// The bytes that a request still waits for.
fn missing(data: &AVAssetResourceLoadingDataRequest, size: u64) -> std::ops::Range<u64> {
    let (from, start, len, to_the_end) = unsafe {
        (
            data.currentOffset(),
            data.requestedOffset(),
            data.requestedLength(),
            data.requestsAllDataToEndOfResource(),
        )
    };
    let unsigned = |value: i64| u64::try_from(value).unwrap_or(0);
    let end = if to_the_end {
        size
    } else {
        unsigned(start.saturating_add(len as i64)).min(size)
    };
    unsigned(from)..end
}
