use crate::{ComputePipeline, DynResource};

pub trait DynComputePipeline: DynResource {
    fn get_subgroup_size(&self) -> Option<u32>;
}

impl<P: ComputePipeline + DynResource> DynComputePipeline for P {
    fn get_subgroup_size(&self) -> Option<u32> {
        P::get_subgroup_size(self)
    }
}
