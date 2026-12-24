// A store that keeps the stamps of its updates names an owned leaf that
// changed alone, so its reader draws that leaf again and nothing beside it.
// Any other change of the leaf's parent in the updates a reader lags by
// stamps the parent itself, whose push covers the leaves.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{MutableState, NodeId, rememberMutableStateOf};
use cranpose_render_common::{
    RenderScene,
    graph_scene::Scene,
    scene_store::{RecordEvents, SceneStamp, SceneVersion},
};
use cranpose_ui::{
    Column, ColumnSpec, Modifier, Size, TestComposition, Text, TextStyle, composable,
    run_test_composition,
};

use crate::scene_probe::{initial_graph, update_scene};

const VIEWPORT: Size = Size::new(200.0, 2000.0);

// What the updates change: the number each label shows, and the padding of
// the column that holds them. A label without a number is not there.
type Numbers = Rc<RefCell<Vec<MutableState<Option<u32>>>>>;
type Padding = Rc<RefCell<Option<MutableState<f32>>>>;

#[composable(no_skip)]
fn Label(number: MutableState<Option<u32>>) {
    if let Some(number) = number.get() {
        Text(
            format!("{number}"),
            Modifier::empty().width(60.0).height(16.0),
            TextStyle::default(),
        );
    }
}

struct Labels {
    composition: TestComposition,
    root: NodeId,
    scene: Scene,
    numbers: Numbers,
    padding: Padding,
}

impl Labels {
    fn new(count: usize) -> Self {
        let (numbers, padding) = (Numbers::default(), Padding::default());
        let (held, held_padding) = (Rc::clone(&numbers), Rc::clone(&padding));
        let mut composition = run_test_composition(move || {
            let padding = rememberMutableStateOf(|| 0.0f32);
            *held_padding.borrow_mut() = Some(padding);
            let held = Rc::clone(&held);
            Column(
                Modifier::empty().padding(padding.get()),
                ColumnSpec::default(),
                move || {
                    for index in 0..count {
                        let number = rememberMutableStateOf(|| Some(index as u32));
                        if held.borrow().len() < count {
                            held.borrow_mut().push(number);
                        }
                        Label(number);
                    }
                },
            );
        });
        let root = composition.root().expect("a root");
        let mut scene = initial_graph(&mut composition, root, VIEWPORT);
        scene.follow(RecordEvents::STAMPS);
        let mut labels = Self {
            composition,
            root,
            scene,
            numbers,
            padding,
        };
        // The store keeps stamps from its next update on.
        labels.show(0, Some(1));
        labels
    }

    fn update(&mut self) {
        update_scene(&mut self.composition, self.root, VIEWPORT, &mut self.scene);
    }

    fn show(&mut self, label: usize, number: Option<u32>) {
        self.numbers.borrow()[label].set(number);
        self.update();
    }

    fn version(&self) -> SceneVersion {
        self.scene.store().version()
    }

    // The leaves that changed alone since `read` and whether their parent is
    // stamped too.
    fn stamped_since(&self, read: SceneVersion) -> (Vec<usize>, bool) {
        let store = self.scene.store();
        let owner = self.scene.root_layer().expect("a scene").id();
        let stamps = store.stamps_since(Some(read)).expect("kept stamps");
        let mut leaves = Vec::new();
        let mut parent_too = false;
        for stamp in stamps {
            match *stamp {
                SceneStamp::Leaf { parent, leaf } => {
                    assert_eq!(parent.id, owner, "the column owns its labels");
                    leaves.push(leaf.index());
                }
                SceneStamp::Record(record) => parent_too |= record.id == owner,
            }
        }
        (leaves, parent_too)
    }
}

#[test]
fn a_changed_text_names_its_leaf_alone() {
    let mut labels = Labels::new(6);
    let before = labels.version();
    labels.show(3, Some(40));
    assert_eq!(labels.stamped_since(before), (vec![3], false));
}

#[test]
fn several_updates_name_each_leaf_they_changed() {
    let mut labels = Labels::new(6);
    let before = labels.version();
    labels.numbers.borrow()[1].set(Some(41));
    labels.show(4, Some(42));
    labels.show(2, Some(43));
    let (mut leaves, parent_too) = labels.stamped_since(before);
    leaves.sort_unstable();
    assert_eq!((leaves, parent_too), (vec![1, 2, 4], false));
}

#[test]
fn a_leaf_that_goes_after_another_changed_stamps_the_parent() {
    let mut labels = Labels::new(6);
    let before = labels.version();
    labels.show(3, Some(40));
    let changed = labels.version();
    labels.show(1, None);
    assert!(
        labels.stamped_since(before).1,
        "the slot named by the first update holds another label now"
    );
    assert_eq!(labels.stamped_since(changed), (Vec::new(), true));

    labels.show(1, Some(7));
    let back = labels.version();
    labels.show(5, Some(44));
    assert_eq!(labels.stamped_since(back), (vec![5], false));
}

#[test]
fn a_parent_that_changes_beside_its_leaf_is_stamped_whatever_changed_first() {
    let mut labels = Labels::new(6);
    let before = labels.version();
    labels.numbers.borrow()[3].set(Some(40));
    labels.padding.borrow().expect("a padding").set(5.0);
    labels.update();
    assert!(labels.stamped_since(before).1);
}

#[test]
fn more_changed_leaves_than_an_update_names_stamp_the_parent() {
    const LABELS: usize = 300;
    let mut labels = Labels::new(LABELS);
    let before = labels.version();
    for number in labels.numbers.borrow().iter() {
        number.set(Some(1000));
    }
    labels.update();
    let (leaves, parent_too) = labels.stamped_since(before);
    assert!(parent_too, "the parent stands for the leaves left out");
    assert!(leaves.len() < LABELS / 2, "{} leaves named", leaves.len());
}
