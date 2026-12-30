// edition:2024
use std::cell::RefCell;
use std::sync::Mutex;

fn notify(f: &dyn Fn()) {
    f();
}

fn check(cell: &RefCell<Vec<i32>>, lock: &Mutex<Vec<i32>>, callback: &dyn Fn()) {
    match cell.borrow().first().copied() {
        Some(_) => callback(),
        None => {}
    }
    if let Some(_) = cell.borrow_mut().pop() {
        notify(callback);
    } else {
        callback();
    }
    while let Some(_) = lock.lock().unwrap().pop() {
        callback();
    }

    let item = cell.borrow_mut().pop();
    if let Some(_) = item {
        callback();
    }
    if cell.borrow().is_empty() {
        callback();
    }
    match { let item = cell.borrow_mut().pop(); item } {
        Some(_) => callback(),
        None => {}
    }
    match drop(cell.borrow()) {
        () => callback(),
    }
    match *cell.borrow() {
        _ if { callback(); false } => {}
        _ => {}
    }
    if let Some(_) = cell.borrow().first() && { callback(); true } {}
    if let Some(first) = cell.borrow().first() {
        let visit = |_: &i32| callback();
        visit(first);
    }
    match cell.borrow() {
        guard => {
            drop(guard);
            callback();
        }
    }
    match { cell.borrow().first().copied() } {
        Some(_) => callback(),
        None => {}
    }
}

fn main() {
    check(&RefCell::new(vec![]), &Mutex::new(vec![]), &|| {});
}
