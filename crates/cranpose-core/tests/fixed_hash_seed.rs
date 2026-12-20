use std::{env, process::Command, thread};

use cranpose_core::collections::map::HashMap;

const ORDER_LINE: &str = "iteration order:";

fn iteration_order() -> Vec<u32> {
    let map: HashMap<u32, ()> = (0..256).map(|key| (key, ())).collect();
    map.keys().copied().collect()
}

fn orders_of_a_new_thread() -> (Vec<u32>, Vec<u32>) {
    thread::spawn(|| (iteration_order(), iteration_order()))
        .join()
        .expect("the thread that fills the maps panicked")
}

fn order_of_a_new_launch() -> String {
    let output = Command::new(env::current_exe().expect("the test binary has a path"))
        .args([
            "--ignored",
            "--exact",
            "fixed_hash_seed::print_the_iteration_order_of_a_new_thread",
            "--nocapture",
        ])
        .output()
        .expect("the test binary launches");
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout)
        .expect("the output is text")
        .lines()
        .find(|line| line.starts_with(ORDER_LINE))
        .expect("the launch printed the order")
        .to_owned()
}

#[test]
#[ignore = "launched by launches_that_create_maps_alike_hash_them_alike"]
fn print_the_iteration_order_of_a_new_thread() {
    println!("{ORDER_LINE} {:?}", orders_of_a_new_thread().0);
}

#[test]
fn launches_that_create_maps_alike_hash_them_alike() {
    assert_eq!(order_of_a_new_launch(), order_of_a_new_launch());
}

#[test]
fn a_map_hashes_alike_however_many_maps_the_thread_made_before_it() {
    let (first, second) = orders_of_a_new_thread();
    assert_eq!(first, second);
}
