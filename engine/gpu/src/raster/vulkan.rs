use ash::vk;

fn vk_error(what: &'static str) -> impl Fn(vk::Result) -> String {
    move |error| format!("could not {what}, {error}")
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Caps {
    pub(crate) d24s8: bool,
    pub(crate) push_descriptor: bool,
    pub(crate) dynamic_state: bool,
    pub(crate) dynamic_state2: bool,
    pub(crate) dynamic_state3: bool,
    pub(crate) pipeline_library: bool,
    pub(crate) fragment_stores: bool,
    pub(crate) logic_op: bool,
}

pub(crate) struct Device {
    _entry: ash::Entry,
    pub(crate) instance: ash::Instance,
    pub(crate) physical: vk::PhysicalDevice,
    pub(crate) family: u32,
    pub(crate) device: ash::Device,
    pub(crate) queue: vk::Queue,
    pub(crate) memory: vk::PhysicalDeviceMemoryProperties,
    pub(crate) caps: Caps,
    pub(crate) name: String,
    pool: vk::CommandPool,
}

pub(crate) struct Buffer {
    pub(crate) buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    pub(crate) size: u64,
    pub(crate) mapped: *mut u8,
}

pub(crate) struct Image {
    pub(crate) image: vk::Image,
    memory: vk::DeviceMemory,
    pub(crate) view: vk::ImageView,
    pub(crate) format: vk::Format,
    pub(crate) extent: (u32, u32),
    pub(crate) layout: vk::ImageLayout,
}

impl Device {
    pub(crate) fn new() -> Result<Device, String> {
        let entry = unsafe { ash::Entry::load() }.map_err(|e| format!("no Vulkan loader, {e}"))?;
        let app = vk::ApplicationInfo::default().application_name(c"pocket-native").api_version(vk::API_VERSION_1_1);
        let instance = unsafe { entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None) }.map_err(vk_error("create an instance"))?;
        match Self::on(entry, instance.clone()) {
            Ok(device) => Ok(device),
            Err(error) => {
                unsafe { instance.destroy_instance(None) };
                Err(error)
            }
        }
    }

    fn on(entry: ash::Entry, instance: ash::Instance) -> Result<Device, String> {
        let devices = unsafe { instance.enumerate_physical_devices() }.map_err(vk_error("list the GPUs"))?;
        let both = vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE;
        let wanted = std::env::var("ZAKURO_VULKAN_DEVICE").ok();
        let mut best: Option<(u32, vk::PhysicalDevice, u32)> = None;
        for physical in devices {
            let (properties, families) = unsafe { (instance.get_physical_device_properties(physical), instance.get_physical_device_queue_family_properties(physical)) };
            let Some(family) = families.iter().position(|f| f.queue_flags.contains(both)) else { continue };
            let name = properties.device_name_as_c_str().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let rank = match (&wanted, properties.device_type) {
                (Some(wanted), _) if name.to_lowercase().contains(&wanted.to_lowercase()) => 0,
                (_, vk::PhysicalDeviceType::DISCRETE_GPU) => 1,
                (_, vk::PhysicalDeviceType::INTEGRATED_GPU) => 2,
                _ => 3,
            };
            if best.is_none_or(|(best, ..)| rank < best) {
                best = Some((rank, physical, family as u32));
            }
        }
        let (_, physical, family) = best.ok_or("no GPU with a graphics and compute queue")?;
        let (properties, memory, features, available) = unsafe {
            (
                instance.get_physical_device_properties(physical),
                instance.get_physical_device_memory_properties(physical),
                instance.get_physical_device_features(physical),
                instance.enumerate_device_extension_properties(physical).unwrap_or_default(),
            )
        };
        let has = |name: &std::ffi::CStr| available.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
        let d24s8 = unsafe { instance.get_physical_device_format_properties(physical, vk::Format::D24_UNORM_S8_UINT) }
            .optimal_tiling_features
            .contains(vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT);
        let caps = Caps {
            d24s8,
            push_descriptor: has(ash::khr::push_descriptor::NAME),
            dynamic_state: has(ash::ext::extended_dynamic_state::NAME),
            dynamic_state2: has(ash::ext::extended_dynamic_state2::NAME),
            dynamic_state3: has(ash::ext::extended_dynamic_state3::NAME),
            pipeline_library: has(ash::ext::graphics_pipeline_library::NAME),
            fragment_stores: features.fragment_stores_and_atomics == vk::TRUE,
            logic_op: features.logic_op == vk::TRUE,
        };
        let priorities = [1.0];
        let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
        let enabled = vk::PhysicalDeviceFeatures::default()
            .fragment_stores_and_atomics(caps.fragment_stores)
            .logic_op(caps.logic_op)
            .depth_clamp(features.depth_clamp == vk::TRUE);
        let mut extensions = Vec::new();
        if caps.push_descriptor {
            extensions.push(ash::khr::push_descriptor::NAME.as_ptr());
        }
        let info = vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_extension_names(&extensions).enabled_features(&enabled);
        let device = unsafe { instance.create_device(physical, &info, None) }.map_err(vk_error("create a device"))?;
        let queue = unsafe { device.get_device_queue(family, 0) };
        let pool_info = vk::CommandPoolCreateInfo::default().queue_family_index(family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        let pool = match unsafe { device.create_command_pool(&pool_info, None) } {
            Ok(pool) => pool,
            Err(error) => {
                unsafe { device.destroy_device(None) };
                return Err(vk_error("create a command pool")(error));
            }
        };
        let name = properties.device_name_as_c_str().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(Device { _entry: entry, instance, physical, family, device, queue, memory, caps, name, pool })
    }

    // D32S8 where the device has no D24S8: reads round it to 24 bits
    pub(crate) fn depth_format(&self) -> vk::Format {
        if self.caps.d24s8 {
            vk::Format::D24_UNORM_S8_UINT
        } else {
            vk::Format::D32_SFLOAT_S8_UINT
        }
    }

    fn memory_type(&self, bits: u32, wanted: vk::MemoryPropertyFlags) -> Result<u32, String> {
        (0..self.memory.memory_type_count)
            .find(|&i| bits & (1 << i) != 0 && self.memory.memory_types[i as usize].property_flags.contains(wanted))
            .ok_or_else(|| format!("no memory of type {:#x}", wanted.as_raw()))
    }

    fn allocate(&self, requirements: vk::MemoryRequirements, wanted: vk::MemoryPropertyFlags) -> Result<vk::DeviceMemory, String> {
        let info = vk::MemoryAllocateInfo::default().allocation_size(requirements.size).memory_type_index(self.memory_type(requirements.memory_type_bits, wanted)?);
        unsafe { self.device.allocate_memory(&info, None) }.map_err(vk_error("allocate memory"))
    }

    pub(crate) fn buffer(&self, size: u64, usage: vk::BufferUsageFlags) -> Result<Buffer, String> {
        let info = vk::BufferCreateInfo::default().size(size).usage(usage).sharing_mode(vk::SharingMode::EXCLUSIVE);
        unsafe {
            let buffer = self.device.create_buffer(&info, None).map_err(vk_error("create a buffer"))?;
            let requirements = self.device.get_buffer_memory_requirements(buffer);
            let memory = self.allocate(requirements, vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)?;
            self.device.bind_buffer_memory(buffer, memory, 0).map_err(vk_error("bind a buffer's memory"))?;
            let mapped = self.device.map_memory(memory, 0, size, vk::MemoryMapFlags::empty()).map_err(vk_error("map a buffer"))? as *mut u8;
            Ok(Buffer { buffer, memory, size, mapped })
        }
    }

    pub(crate) fn image(&self, format: vk::Format, (width, height): (u32, u32), usage: vk::ImageUsageFlags) -> Result<Image, String> {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D { width, height, depth: 1 })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        unsafe {
            let image = self.device.create_image(&info, None).map_err(vk_error("create an image"))?;
            let requirements = self.device.get_image_memory_requirements(image);
            let memory = self.allocate(requirements, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
            self.device.bind_image_memory(image, memory, 0).map_err(vk_error("bind an image's memory"))?;
            let range = vk::ImageSubresourceRange::default().aspect_mask(aspect(format)).level_count(1).layer_count(1);
            let view_info = vk::ImageViewCreateInfo::default().image(image).view_type(vk::ImageViewType::TYPE_2D).format(format).subresource_range(range);
            let view = self.device.create_image_view(&view_info, None).map_err(vk_error("create an image view"))?;
            Ok(Image { image, memory, view, format, extent: (width, height), layout: vk::ImageLayout::UNDEFINED })
        }
    }

    pub(crate) fn destroy_buffer(&self, buffer: Buffer) {
        unsafe {
            self.device.destroy_buffer(buffer.buffer, None);
            self.device.free_memory(buffer.memory, None);
        }
    }

    pub(crate) fn destroy_image(&self, image: Image) {
        unsafe {
            self.device.destroy_image_view(image.view, None);
            self.device.destroy_image(image.image, None);
            self.device.free_memory(image.memory, None);
        }
    }

    pub(crate) fn now<R>(&self, record: impl FnOnce(vk::CommandBuffer) -> R) -> Result<R, String> {
        let info = vk::CommandBufferAllocateInfo::default().command_pool(self.pool).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1);
        unsafe {
            let command = self.device.allocate_command_buffers(&info).map_err(vk_error("allocate a command buffer"))?[0];
            let begin = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            self.device.begin_command_buffer(command, &begin).map_err(vk_error("begin a command buffer"))?;
            let result = record(command);
            self.device.end_command_buffer(command).map_err(vk_error("end a command buffer"))?;
            let fence = self.device.create_fence(&vk::FenceCreateInfo::default(), None).map_err(vk_error("create a fence"))?;
            let commands = [command];
            let submit = [vk::SubmitInfo::default().command_buffers(&commands)];
            let waited = self.device.queue_submit(self.queue, &submit, fence).and_then(|_| self.device.wait_for_fences(&[fence], true, u64::MAX));
            self.device.destroy_fence(fence, None);
            self.device.free_command_buffers(self.pool, &commands);
            waited.map_err(vk_error("run commands"))?;
            Ok(result)
        }
    }

    pub(crate) fn transition(&self, command: vk::CommandBuffer, image: &mut Image, to: vk::ImageLayout) {
        if image.layout == to {
            return;
        }
        let range = vk::ImageSubresourceRange::default().aspect_mask(aspect(image.format)).level_count(1).layer_count(1);
        let barrier = vk::ImageMemoryBarrier::default()
            .old_layout(image.layout)
            .new_layout(to)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image.image)
            .subresource_range(range)
            .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
            .dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE);
        unsafe {
            self.device.cmd_pipeline_barrier(command, vk::PipelineStageFlags::ALL_COMMANDS, vk::PipelineStageFlags::ALL_COMMANDS, vk::DependencyFlags::empty(), &[], &[], &[barrier]);
        }
        image.layout = to;
    }

    pub(crate) fn read(&self, image: &mut Image, bytes_per_pixel: u32) -> Result<Vec<u8>, String> {
        let (width, height) = image.extent;
        let size = (width * height * bytes_per_pixel) as u64;
        let staging = self.buffer(size, vk::BufferUsageFlags::TRANSFER_DST)?;
        let aspect = if aspect(image.format).contains(vk::ImageAspectFlags::DEPTH) { vk::ImageAspectFlags::DEPTH } else { vk::ImageAspectFlags::COLOR };
        let read = self.now(|command| {
            self.transition(command, image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
            let region = vk::BufferImageCopy::default()
                .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(aspect).layer_count(1))
                .image_extent(vk::Extent3D { width, height, depth: 1 });
            unsafe { self.device.cmd_copy_image_to_buffer(command, image.image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, staging.buffer, &[region]) };
        });
        let bytes = read.map(|_| unsafe { std::slice::from_raw_parts(staging.mapped, size as usize) }.to_vec());
        self.destroy_buffer(staging);
        bytes
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_command_pool(self.pool, None);
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

fn aspect(format: vk::Format) -> vk::ImageAspectFlags {
    match format {
        vk::Format::D16_UNORM | vk::Format::D32_SFLOAT => vk::ImageAspectFlags::DEPTH,
        vk::Format::D24_UNORM_S8_UINT | vk::Format::D32_SFLOAT_S8_UINT => vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL,
        _ => vk::ImageAspectFlags::COLOR,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cleared_image_reads_back_as_cleared() {
        let device = match Device::new() {
            Ok(device) => device,
            Err(error) => return eprintln!("no Vulkan here, {error}"),
        };
        eprintln!("vulkan device {} {:?}", device.name, device.caps);
        let mut image = device.image(vk::Format::R8G8B8A8_UNORM, (400, 240), vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::COLOR_ATTACHMENT).unwrap();
        device
            .now(|command| {
                device.transition(command, &mut image, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
                let clear = vk::ClearColorValue { float32: [1.0, 0.5, 0.0, 1.0] };
                let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
                unsafe { device.device.cmd_clear_color_image(command, image.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &clear, &[range]) };
            })
            .unwrap();
        let bytes = device.read(&mut image, 4).unwrap();
        assert_eq!(bytes.len(), 400 * 240 * 4);
        assert!(bytes.chunks(4).all(|p| p[0] == 255 && (127..=128).contains(&p[1]) && p[2] == 0 && p[3] == 255), "first pixel {:?}", &bytes[..4]);
        let mut depth = device.image(device.depth_format(), (64, 64), vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT).unwrap();
        device
            .now(|command| {
                device.transition(command, &mut depth, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
                let clear = vk::ClearDepthStencilValue { depth: 0.5, stencil: 7 };
                let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL).level_count(1).layer_count(1);
                unsafe { device.device.cmd_clear_depth_stencil_image(command, depth.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &clear, &[range]) };
            })
            .unwrap();
        let bytes = device.read(&mut depth, 4).unwrap();
        let first = u32::from_le_bytes(bytes[..4].try_into().unwrap());
        if device.caps.d24s8 {
            assert!((0x7F_FFFF..=0x80_0000).contains(&(first & 0xFF_FFFF)), "D24 half way, {first:08X}");
        } else {
            assert_eq!(f32::from_bits(first), 0.5);
        }
        device.destroy_image(image);
        device.destroy_image(depth);
    }
}
