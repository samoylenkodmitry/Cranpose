mod applier_disposal;
mod blocking_work;
mod callback_parameters;
mod computed_locals;
mod computed_state;
mod deferred_parent_retention;
mod derived_state_closure;
mod derived_state_in_handlers;
mod derived_state_owner;
mod derived_state_return;
mod disposal_batch;
mod dispose_order;
mod effect_cancellation;
mod effects_and_frames;
mod emit_in_place;
#[cfg(not(target_arch = "wasm32"))]
#[path = "support/finish.rs"]
mod finish;
#[cfg(feature = "fixed-hash-seed")]
mod fixed_hash_seed;
mod global_writes;
#[cfg(feature = "host-timers")]
mod host_timers;
mod late_node_records;
mod lent_node;
mod lifetime_cancellation;
mod measure_subcompose_disposal;
mod memory_applier_slab;
mod movable_lifetime;
mod nested_context;
mod node_marks;
mod node_slab_invariants;
mod node_sources;
mod observer_registrations;
#[path = "support/one_body.rs"]
mod one_body;
mod ordered_nodes;
#[path = "support/ordered_parent.rs"]
mod ordered_parent;
mod parked_gap_cursor;
mod parts_that_come_and_go;
mod pausable_content;
mod process_ids;
mod recompose_ancestors_first;
mod recompose_child_order;
mod recompose_queue_order;
#[cfg(feature = "inspection")]
mod recomposition_inspection;
mod returned_values;
mod runtimes_on_one_thread;
mod scene_attachment_scratch;
mod scope_read_fast_path;
mod scopes_on_demand;
mod shadowed_names;
mod short_delays;
mod slot_payload_slab;
mod snapshot_observation;
mod snapshot_runtime_thread_isolation;
mod stage_times;
mod state_hooks;
mod static_locals;
mod subcompose_keys;
mod subcomposition_commands;
mod subtree_inserts;
mod task_wakes;
#[path = "support/tracked_parent.rs"]
mod tracked_parent;
mod typed_reads;
mod unapplied_writes;
mod update_during_apply;
mod value_slot_handle_ui;
mod watcher_schedule_batching;
mod worker_jobs;
mod written_state_cleanup;
