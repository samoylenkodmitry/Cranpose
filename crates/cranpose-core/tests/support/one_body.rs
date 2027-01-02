// A composition whose root runs one body again when a state that it reads
// changes.

use std::rc::Rc;

use cranpose_core::{Composition, MemoryApplier, location_key};

pub(crate) fn composition() -> Composition<MemoryApplier> {
    Composition::new(MemoryApplier::new())
}

pub(crate) fn recompose(composition: &mut Composition<MemoryApplier>) {
    composition
        .process_invalid_scopes()
        .expect("recomposition succeeds");
}

pub(crate) fn render(composition: &mut Composition<MemoryApplier>, body: impl Fn() + 'static) {
    let body: Rc<dyn Fn()> = Rc::new(body);
    composition
        .render(location_key(file!(), line!(), column!()), move || {
            cranpose_core::with_current_composer(|composer| {
                composer.with_group(location_key(file!(), line!(), column!()), |composer| {
                    let again = Rc::clone(&body);
                    composer.set_recompose_callback(move |_| again());
                    body();
                });
            });
        })
        .expect("render succeeds");
}
