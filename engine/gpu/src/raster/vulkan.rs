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
    /// pipelines linked from halves the driver compiles once each
    pub(crate) pipeline_library: bool,
    pub(crate) fragment_stores: bool,
    pub(crate) logic_op: bool,
    pub(crate) etc2: bool,
    pub(crate) clip_control: bool,
    /// vertices' whole numbers read as floats, which a driver need not do
    pub(crate) scaled: bool,
    /// images and semaphores GL can take in through file descriptors
    pub(crate) share: bool,
    /// images in buffers of the display's kernel driver
    pub(crate) planes: bool,
    /// images in Android's hardware buffers, and semaphores whose signals
    /// go out and come in as sync files, which GL takes and gives through EGL
    pub(crate) buffers: bool,
    /// semaphores whose signals go out as sync files, which say when
    pub(crate) sync_files: bool,
    /// how much memory the driver would give this process
    pub(crate) budget: bool,
    /// VK_KHR_load_store_op_none or VK_EXT_load_store_op_none
    pub(crate) dynamic_blend: bool,
    pub(crate) store_op_none: bool,
}

pub(crate) struct Device {
    _entry: ash::Entry,
    pub(crate) instance: ash::Instance,
    pub(crate) physical: vk::PhysicalDevice,
    pub(crate) family: u32,
    pub(crate) device: ash::Device,
    pub(crate) queue: vk::Queue,
    /// where a draw finds the shaders a thread compiled ahead, none when the
    /// driver has its own place for them
    pub(crate) cache: vk::PipelineCache,
    pub(crate) memory: vk::PhysicalDeviceMemoryProperties,
    pub(crate) caps: Caps,
    pub(crate) name: String,
    /// the driver's name and version, as it gives them
    pub(crate) driver: String,
    /// Mali, by ARM's driver or PanVK: it draws in tiles, and a picture's
    /// copy by compute shader takes it twice what drawing the picture does
    pub(crate) paints: bool,
    /// the driver takes enough push constants for a draw's constants and its
    /// vertex program's: Mali keeps those used the most in registers, where
    /// each read of a buffer is a load, half the time of a vertex
    pub(crate) pushes: bool,
    /// Turnip, which can't always tell how a hardware buffer is laid out
    #[cfg(target_os = "android")]
    pub(crate) turnip: bool,
    /// the longest side the driver takes for an image, a framebuffer and
    /// the viewport
    pub(crate) largest: u32,
    pub(crate) pool: vk::CommandPool,
    pub(crate) push: Option<ash::khr::push_descriptor::Device>,
    pub(crate) dynamic3: Option<ash::ext::extended_dynamic_state3::Device>,
    pub(crate) dynamic: Option<ash::ext::extended_dynamic_state::Device>,
    pub(crate) memory_fd: Option<ash::khr::external_memory_fd::Device>,
    pub(crate) semaphore_fd: Option<ash::khr::external_semaphore_fd::Device>,
    /// the parts of linked pipelines, which those still point into
    parts: std::sync::Mutex<std::collections::HashMap<vk::Pipeline, Vec<vk::Pipeline>>>,
    /// our PanVK's, a draw's lowest and highest index, so it reads none of
    /// them back
    pub(crate) index_range: Option<unsafe extern "system" fn(vk::CommandBuffer, u32, u32)>,
    #[cfg(target_os = "android")]
    pub(crate) hardware_buffers: Option<ash::android::external_memory_android_hardware_buffer::Device>,
    /// the queue family a hardware buffer's image goes to for GL
    #[cfg(target_os = "android")]
    pub(crate) foreign: u32,
    /// the device's and the driver's, which GL's must match to share
    pub(crate) uuids: ([u8; 16], [u8; 16]),
}

pub(crate) struct Buffer {
    pub(crate) buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    pub(crate) size: u64,
    pub(crate) mapped: *mut u8,
    /// cached memory the GPU does not see into, nor the other way round.
    incoherent: bool,
}

pub(crate) struct Image {
    pub(crate) image: vk::Image,
    memory: vk::DeviceMemory,
    pub(crate) view: vk::ImageView,
    pub(crate) sampled: vk::ImageView,
    pub(crate) stencil: vk::ImageView,
    /// level 0 as r32ui, for a shadow map's atomics
    pub(crate) atomic: vk::ImageView,
    /// the image alone as a target, made the first time a copy is drawn into it
    pub(crate) framebuffer: vk::Framebuffer,
    pub(crate) format: vk::Format,
    pub(crate) extent: (u32, u32),
    pub(crate) layout: vk::ImageLayout,
    pub(crate) levels: u32,
    pub(crate) layers: u32,
    pub(crate) has_storage: bool,
}

impl Device {
    pub(crate) fn new() -> Result<Device, String> {
        let (entry, custom) = entry()?;
        let app = vk::ApplicationInfo::default().application_name(c"pocket-native").api_version(vk::API_VERSION_1_1);
        let instance = unsafe { entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None) }.map_err(vk_error("create an instance"))?;
        // a handle kept here, the library loaded till a failed start's instance is gone
        match Self::on(entry.clone(), instance.clone()) {
            Ok(device) => {
                // adrenotools loads the system's driver when its hook fails
                let drawing = library_of(device.device.fp_v1_0().cmd_draw as *const std::ffi::c_void);
                if let Some(library) = custom.filter(|library| std::fs::canonicalize(library).ok() != drawing) {
                    log::error!("the Vulkan driver fell back to the system's: {} draws, not {}, {}", drawing.unwrap_or_default().display(), library.display(), device.driver);
                    FELL_BACK.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                Ok(device)
            }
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
        let mut dynamic3_features = vk::PhysicalDeviceExtendedDynamicState3FeaturesEXT::default();
        let mut dynamic_features = vk::PhysicalDeviceExtendedDynamicStateFeaturesEXT::default();
        let mut clip_features = vk::PhysicalDeviceDepthClipControlFeaturesEXT::default();
        let mut features2 = vk::PhysicalDeviceFeatures2::default().push_next(&mut dynamic_features).push_next(&mut dynamic3_features).push_next(&mut clip_features);
        unsafe { instance.get_physical_device_features2(physical, &mut features2) };
        let sync = if has(ash::khr::external_semaphore_fd::NAME) {
            let mut sync = vk::ExternalSemaphoreProperties::default();
            let info = vk::PhysicalDeviceExternalSemaphoreInfo::default().handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
            unsafe { instance.get_physical_device_external_semaphore_properties(physical, &info, &mut sync) };
            sync.external_semaphore_features
        } else {
            vk::ExternalSemaphoreFeatureFlags::empty()
        };
        let mut caps = Caps {
            d24s8,
            push_descriptor: has(ash::khr::push_descriptor::NAME),
            dynamic_state: has(ash::ext::extended_dynamic_state::NAME) && dynamic_features.extended_dynamic_state == vk::TRUE,
            dynamic_state2: has(ash::ext::extended_dynamic_state2::NAME),
            dynamic_state3: has(ash::ext::extended_dynamic_state3::NAME),
            pipeline_library: has(ash::ext::graphics_pipeline_library::NAME) && has(ash::khr::pipeline_library::NAME),
            fragment_stores: features.fragment_stores_and_atomics == vk::TRUE,
            logic_op: features.logic_op == vk::TRUE,
            etc2: features.texture_compression_etc2 == vk::TRUE,
            scaled: std::env::var_os("ZAKURO_VK_UNSCALED").is_none()
                && SCALED_FORMATS.into_iter().flatten().all(|format| unsafe { instance.get_physical_device_format_properties(physical, format) }.buffer_features.contains(vk::FormatFeatureFlags::VERTEX_BUFFER)),
            clip_control: has(ash::ext::depth_clip_control::NAME) && clip_features.depth_clip_control == vk::TRUE,
            share: has(ash::khr::external_memory_fd::NAME) && has(ash::khr::external_semaphore_fd::NAME),
            planes: has(ash::khr::external_memory_fd::NAME) && has(ash::ext::external_memory_dma_buf::NAME),
            buffers: cfg!(target_os = "android") && has(ash::android::external_memory_android_hardware_buffer::NAME) && sync.contains(vk::ExternalSemaphoreFeatureFlags::EXPORTABLE | vk::ExternalSemaphoreFeatureFlags::IMPORTABLE),
            sync_files: sync.contains(vk::ExternalSemaphoreFeatureFlags::EXPORTABLE),
            budget: has(ash::ext::memory_budget::NAME),
            dynamic_blend: has(ash::ext::extended_dynamic_state3::NAME)
                && dynamic3_features.extended_dynamic_state3_color_blend_enable == vk::TRUE
                && dynamic3_features.extended_dynamic_state3_color_blend_equation == vk::TRUE
                && dynamic3_features.extended_dynamic_state3_color_write_mask == vk::TRUE,
            store_op_none: has(ash::khr::load_store_op_none::NAME) || has(ash::ext::load_store_op_none::NAME),
        };
        if !caps.push_descriptor {
            return Err("the driver has no push descriptors".to_owned());
        }
        let limits = properties.limits;
        let pushes = limits.max_push_constants_size >= PUSHED;
        PUSHES.store(pushes, std::sync::atomic::Ordering::Relaxed);
        let largest = [limits.max_image_dimension2_d, limits.max_framebuffer_width, limits.max_framebuffer_height, limits.max_viewport_dimensions[0], limits.max_viewport_dimensions[1]].into_iter().min().unwrap_or(0);
        let (uuids, driver) = {
            let named = properties.api_version >= vk::API_VERSION_1_2 || has(ash::khr::driver_properties::NAME);
            let mut ids = vk::PhysicalDeviceIDProperties::default();
            let mut driver = vk::PhysicalDeviceDriverProperties::default();
            let mut both = vk::PhysicalDeviceProperties2::default().push_next(&mut ids);
            if named {
                both = both.push_next(&mut driver);
            }
            unsafe { instance.get_physical_device_properties2(physical, &mut both) };
            let text = |name: Result<&std::ffi::CStr, _>| name.map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            ((ids.device_uuid, ids.driver_uuid), if named { format!("{} {} (driver id {})", text(driver.driver_name_as_c_str()), text(driver.driver_info_as_c_str()), driver.driver_id.as_raw()) } else { String::new() })
        };
        caps.clip_control &= std::env::var_os("ZAKURO_VK_DEPTH").is_none();
        // Adreno's: the others compile halves by themselves anyway, make
        // slower ones of them or haven't been tried
        caps.pipeline_library &= std::env::var("ZAKURO_VK_HALVES").map_or(driver.contains("(driver id 18)"), |on| on == "1");
        SCALED.store(caps.scaled, std::sync::atomic::Ordering::Relaxed);
        GL_DEPTH.store(caps.clip_control, std::sync::atomic::Ordering::Relaxed);
        let priorities = [1.0];
        let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
        let enabled = vk::PhysicalDeviceFeatures::default()
            .fragment_stores_and_atomics(caps.fragment_stores)
            .logic_op(caps.logic_op)
            .texture_compression_etc2(caps.etc2)
            .depth_clamp(features.depth_clamp == vk::TRUE);
        let mut extensions = Vec::new();
        for (on, name) in [
            (caps.push_descriptor, ash::khr::push_descriptor::NAME),
            (caps.dynamic_blend, ash::ext::extended_dynamic_state3::NAME),
            (caps.dynamic_state, ash::ext::extended_dynamic_state::NAME),
            (caps.clip_control, ash::ext::depth_clip_control::NAME),
            (caps.pipeline_library, ash::khr::pipeline_library::NAME),
            (caps.pipeline_library, ash::ext::graphics_pipeline_library::NAME),
            (caps.share || caps.planes, ash::khr::external_memory_fd::NAME),
            (caps.planes, ash::ext::external_memory_dma_buf::NAME),
            (caps.share || caps.sync_files, ash::khr::external_semaphore_fd::NAME),
            (caps.buffers, ash::android::external_memory_android_hardware_buffer::NAME),
            (caps.buffers && has(ash::ext::queue_family_foreign::NAME), ash::ext::queue_family_foreign::NAME),
            (caps.budget, ash::ext::memory_budget::NAME),
            (has(ash::khr::load_store_op_none::NAME), ash::khr::load_store_op_none::NAME),
            (!has(ash::khr::load_store_op_none::NAME) && has(ash::ext::load_store_op_none::NAME), ash::ext::load_store_op_none::NAME),
        ] {
            if on {
                extensions.push(name.as_ptr());
            }
        }
        let mut dynamic_on = vk::PhysicalDeviceExtendedDynamicStateFeaturesEXT::default().extended_dynamic_state(true);
        let mut dynamic3_on = vk::PhysicalDeviceExtendedDynamicState3FeaturesEXT::default()
            .extended_dynamic_state3_color_blend_enable(true)
            .extended_dynamic_state3_color_blend_equation(true)
            .extended_dynamic_state3_color_write_mask(true);
        let mut clip_on = vk::PhysicalDeviceDepthClipControlFeaturesEXT::default().depth_clip_control(true);
        let mut library_on = vk::PhysicalDeviceGraphicsPipelineLibraryFeaturesEXT::default().graphics_pipeline_library(true);
        let mut info = vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_extension_names(&extensions).enabled_features(&enabled);
        if caps.dynamic_blend {
            info = info.push_next(&mut dynamic3_on);
        }
        if caps.dynamic_state {
            info = info.push_next(&mut dynamic_on);
        }
        if caps.pipeline_library {
            info = info.push_next(&mut library_on);
        }
        if caps.clip_control {
            info = info.push_next(&mut clip_on);
        }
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
        // Mesa's drivers keep their shaders on disk, where a draw finds them
        // as quickly and they take no memory
        let cache = if driver.contains("Mesa") { vk::PipelineCache::null() } else { unsafe { device.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None) }.unwrap_or_default() };
        let name = properties.device_name_as_c_str().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let push = caps.push_descriptor.then(|| ash::khr::push_descriptor::Device::new(&instance, &device));
        let dynamic3 = caps.dynamic_blend.then(|| ash::ext::extended_dynamic_state3::Device::new(&instance, &device));
        let dynamic = caps.dynamic_state.then(|| ash::ext::extended_dynamic_state::Device::new(&instance, &device));
        let memory_fd = (caps.share || caps.planes).then(|| ash::khr::external_memory_fd::Device::new(&instance, &device));
        let semaphore_fd = (caps.share || caps.sync_files).then(|| ash::khr::external_semaphore_fd::Device::new(&instance, &device));
        // SAFETY: the driver gives it with this signature
        let index_range = unsafe { (instance.fp_v1_0().get_device_proc_addr)(device.handle(), c"vkCmdSetIndexRangePN".as_ptr()) }
            .map(|set| unsafe { std::mem::transmute::<unsafe extern "system" fn(), unsafe extern "system" fn(vk::CommandBuffer, u32, u32)>(set) });
        #[cfg(target_os = "android")]
        let hardware_buffers = caps.buffers.then(|| ash::android::external_memory_android_hardware_buffer::Device::new(&instance, &device));
        #[cfg(target_os = "android")]
        let foreign = if has(ash::ext::queue_family_foreign::NAME) { vk::QUEUE_FAMILY_FOREIGN_EXT } else { vk::QUEUE_FAMILY_EXTERNAL };
        Ok(Device {
            _entry: entry,
            instance,
            physical,
            family,
            device,
            queue,
            cache,
            memory,
            caps,
            name,
            #[cfg(target_os = "android")]
            turnip: driver.contains("(driver id 18)"),
            pushes,
            paints: driver.contains("(driver id 20)") || driver.contains("(driver id 9)") || std::env::var_os("ZAKURO_VK_PAINT").is_some(),
            driver,
            largest,
            pool,
            push,
            dynamic3,
            dynamic,
            memory_fd,
            semaphore_fd,
            parts: Default::default(),
            index_range,
            #[cfg(target_os = "android")]
            hardware_buffers,
            #[cfg(target_os = "android")]
            foreign,
            uuids,
        })
    }

    // D32S8 where the device has no D24S8: reads round it to 24 bits
    pub(crate) fn supports(&self, format: vk::Format, features: vk::FormatFeatureFlags) -> bool {
        unsafe { self.instance.get_physical_device_format_properties(self.physical, format) }.optimal_tiling_features.contains(features)
    }

    pub(crate) fn depth_format(&self) -> vk::Format {
        if self.caps.d24s8 {
            vk::Format::D24_UNORM_S8_UINT
        } else {
            vk::Format::D32_SFLOAT_S8_UINT
        }
    }

    /// a buffer the CPU reads what the GPU wrote from, in cached memory where
    /// there is some: write-combined or the card's own, reads crawl.
    pub(crate) fn readback(&self, size: u64) -> Result<Buffer, String> {
        let cached = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT | vk::MemoryPropertyFlags::HOST_CACHED;
        self.buffer_in(size, vk::BufferUsageFlags::TRANSFER_DST, cached)
            .or_else(|_| {
                // cached but not coherent, as Mali has it: what the CPU holds
                // of it is let go of before each read
                let mut buffer = self.buffer_in(size, vk::BufferUsageFlags::TRANSFER_DST, cached & !vk::MemoryPropertyFlags::HOST_COHERENT)?;
                buffer.incoherent = true;
                let range = vk::MappedMemoryRange::default().memory(buffer.memory).size(vk::WHOLE_SIZE);
                unsafe { self.device.flush_mapped_memory_ranges(&[range]) }.map_err(vk_error("flush a buffer"))?;
                Ok::<_, String>(buffer)
            })
            .or_else(|_| self.buffer(size, vk::BufferUsageFlags::TRANSFER_DST))
    }

    fn memory_type(&self, bits: u32, wanted: vk::MemoryPropertyFlags) -> Result<u32, String> {
        (0..self.memory.memory_type_count)
            .find(|&i| bits & (1 << i) != 0 && self.memory.memory_types[i as usize].property_flags.contains(wanted))
            .ok_or_else(|| format!("no memory of type {:#x}", wanted.as_raw()))
    }

    fn allocate(&self, requirements: vk::MemoryRequirements, wanted: vk::MemoryPropertyFlags) -> Result<vk::DeviceMemory, String> {
        let info = vk::MemoryAllocateInfo::default().allocation_size(requirements.size).memory_type_index(self.memory_type(requirements.memory_type_bits, wanted)?);
        unsafe { self.device.allocate_memory(&info, None) }.map_err(|error| {
            if matches!(error, vk::Result::ERROR_OUT_OF_DEVICE_MEMORY | vk::Result::ERROR_OUT_OF_HOST_MEMORY) {
                SHORT.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            vk_error("allocate memory")(error)
        })
    }

    /// what the driver would give this process of the memory images go in,
    /// in MiB, where it says.
    pub(crate) fn budget_mib(&self) -> Option<u64> {
        if !self.caps.budget {
            return None;
        }
        let heap = self.memory.memory_types[self.memory_type(!0, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok()? as usize].heap_index as usize;
        let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let mut properties = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
        unsafe { self.instance.get_physical_device_memory_properties2(self.physical, &mut properties) };
        Some(budget.heap_budget[heap] >> 20).filter(|&mib| mib > 0)
    }

    pub(crate) fn buffer(&self, size: u64, usage: vk::BufferUsageFlags) -> Result<Buffer, String> {
        self.buffer_in(size, usage, vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)
    }

    fn buffer_in(&self, size: u64, usage: vk::BufferUsageFlags, wanted: vk::MemoryPropertyFlags) -> Result<Buffer, String> {
        let info = vk::BufferCreateInfo::default().size(size).usage(usage).sharing_mode(vk::SharingMode::EXCLUSIVE);
        unsafe {
            let buffer = self.device.create_buffer(&info, None).map_err(vk_error("create a buffer"))?;
            let requirements = self.device.get_buffer_memory_requirements(buffer);
            let memory = match self.allocate(requirements, wanted) {
                Ok(memory) => memory,
                Err(error) => {
                    self.device.destroy_buffer(buffer, None);
                    return Err(error);
                }
            };
            self.device.bind_buffer_memory(buffer, memory, 0).map_err(vk_error("bind a buffer's memory"))?;
            let mapped = self.device.map_memory(memory, 0, size, vk::MemoryMapFlags::empty()).map_err(vk_error("map a buffer"))? as *mut u8;
            std::ptr::write_bytes(mapped, 0, size as usize);
            Ok(Buffer { buffer, memory, size, mapped, incoherent: false })
        }
    }

    #[cfg(test)]
    pub(crate) fn image(&self, format: vk::Format, extent: (u32, u32), usage: vk::ImageUsageFlags) -> Result<Image, String> {
        self.image_with(format, extent, usage, 1, false, vk::ComponentMapping::default(), false)
    }

    pub(crate) fn image_with(&self, format: vk::Format, (width, height): (u32, u32), usage: vk::ImageUsageFlags, levels: u32, cube: bool, components: vk::ComponentMapping, atomic: bool) -> Result<Image, String> {
        let layers = if cube { 6 } else { 1 };
        let info = vk::ImageCreateInfo::default()
            .flags(if cube { vk::ImageCreateFlags::CUBE_COMPATIBLE } else if atomic { vk::ImageCreateFlags::MUTABLE_FORMAT } else { vk::ImageCreateFlags::empty() })
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D { width, height, depth: 1 })
            .mip_levels(levels)
            .array_layers(layers)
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
            let view_type = if cube { vk::ImageViewType::CUBE } else { vk::ImageViewType::TYPE_2D };
            let view_of = |aspect_mask| {
                let range = vk::ImageSubresourceRange::default().aspect_mask(aspect_mask).level_count(levels).layer_count(layers);
                let info = vk::ImageViewCreateInfo::default().image(image).view_type(view_type).format(format).components(components).subresource_range(range);
                self.device.create_image_view(&info, None)
            };
            let views = view_of(aspect(format)).and_then(|view| {
                let only = |mask| if aspect(format).contains(mask) { view_of(mask) } else { Ok(view) };
                let sampled = only(vk::ImageAspectFlags::DEPTH).inspect_err(|_| self.device.destroy_image_view(view, None))?;
                let stencil = only(vk::ImageAspectFlags::STENCIL).inspect_err(|_| {
                    if sampled != view {
                        self.device.destroy_image_view(sampled, None);
                    }
                    self.device.destroy_image_view(view, None);
                })?;
                let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
                let info = vk::ImageViewCreateInfo::default().image(image).view_type(vk::ImageViewType::TYPE_2D).format(vk::Format::R32_UINT).subresource_range(range);
                let atomic = if atomic { self.device.create_image_view(&info, None).inspect_err(|_| self.device.destroy_image_view(view, None))? } else { vk::ImageView::null() };
                Ok((view, sampled, stencil, atomic))
            });
            let (view, sampled, stencil, atomic) = match views {
                Ok(views) => views,
                Err(error) => {
                    self.device.destroy_image(image, None);
                    self.device.free_memory(memory, None);
                    return Err(vk_error("create an image view")(error));
                }
            };
            Ok(Image { image, memory, view, sampled, stencil, atomic, framebuffer: vk::Framebuffer::null(), format, extent: (width, height), layout: vk::ImageLayout::UNDEFINED, levels, layers, has_storage: usage.contains(vk::ImageUsageFlags::STORAGE) })
        }
    }

    pub(crate) fn destroy_buffer(&self, buffer: &Buffer) {
        unsafe {
            self.device.destroy_buffer(buffer.buffer, None);
            self.device.free_memory(buffer.memory, None);
        }
    }

    pub(crate) fn destroy_image(&self, image: Image) {
        unsafe {
            for extra in [image.sampled, image.stencil, image.atomic] {
                if extra != image.view && extra != vk::ImageView::null() {
                    self.device.destroy_image_view(extra, None);
                }
            }
            if image.framebuffer != vk::Framebuffer::null() {
                self.device.destroy_framebuffer(image.framebuffer, None);
            }
            self.device.destroy_image_view(image.view, None);
            self.device.destroy_image(image.image, None);
            self.device.free_memory(image.memory, None);
        }
    }

    #[cfg(test)]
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
            let waited = self.device.queue_submit(self.queue, &submit, fence).and_then(|_| self.finish(fence));
            self.device.destroy_fence(fence, None);
            self.device.free_command_buffers(self.pool, &commands);
            waited.map_err(vk_error("run commands"))?;
            Ok(result)
        }
    }

    /// waits until the GPU is done with what has the fence.
    pub(crate) fn finish(&self, fence: vk::Fence) -> Result<(), vk::Result> {
        let mut result = Ok(());
        crate::wait_for_gpu(|most| {
            // SAFETY: the fence is the caller's, submitted before
            result = unsafe { self.device.wait_for_fences(&[fence], true, most) };
            result != Err(vk::Result::TIMEOUT)
        });
        result
    }

    /// a colour image for GL, its memory made by `allocate` for the image:
    /// shared as the handle's kind, or in plain rows with none.
    fn external_image(&self, (width, height): (u32, u32), handle: Option<vk::ExternalMemoryHandleTypeFlags>, allocate: impl FnOnce(vk::Image) -> Result<vk::DeviceMemory, String>) -> Result<Image, String> {
        let format = vk::Format::R8G8B8A8_UNORM;
        let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(handle.unwrap_or_default());
        let mut info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D { width, height, depth: 1 })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(if handle.is_some() { vk::ImageTiling::OPTIMAL } else { vk::ImageTiling::LINEAR })
            .usage(vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::COLOR_ATTACHMENT)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        if handle.is_some() {
            info = info.push_next(&mut external);
        }
        unsafe {
            let image = self.device.create_image(&info, None).map_err(vk_error("create a shared image"))?;
            let memory = match allocate(image) {
                Ok(memory) => memory,
                Err(error) => {
                    self.device.destroy_image(image, None);
                    return Err(error);
                }
            };
            let range = vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
            let view = self.device.bind_image_memory(image, memory, 0).map_err(vk_error("bind shared memory")).and_then(|_| {
                let info = vk::ImageViewCreateInfo::default().image(image).view_type(vk::ImageViewType::TYPE_2D).format(format).subresource_range(range);
                self.device.create_image_view(&info, None).map_err(vk_error("create a shared image's view"))
            });
            match view {
                Ok(view) => Ok(Image { image, memory, view, sampled: view, stencil: view, atomic: vk::ImageView::null(), framebuffer: vk::Framebuffer::null(), format, extent: (width, height), layout: vk::ImageLayout::UNDEFINED, levels: 1, layers: 1, has_storage: false }),
                Err(error) => {
                    self.device.destroy_image(image, None);
                    self.device.free_memory(memory, None);
                    Err(error)
                }
            }
        }
    }

    /// a colour image GL takes in through a file descriptor, with the size
    /// of its memory and the descriptor.
    pub(crate) fn shared_image(&self, extent: (u32, u32)) -> Result<(Image, u64, i32), String> {
        let memory_fd = self.memory_fd.as_ref().ok_or("no external memory")?;
        let handle = vk::ExternalMemoryHandleTypeFlags::OPAQUE_FD;
        let mut size = 0;
        let image = self.external_image(extent, Some(handle), |image| unsafe {
            let requirements = self.device.get_image_memory_requirements(image);
            size = requirements.size;
            let kind = self.memory_type(requirements.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(handle);
            let info = vk::MemoryAllocateInfo::default().allocation_size(requirements.size).memory_type_index(kind).push_next(&mut dedicated).push_next(&mut export);
            self.device.allocate_memory(&info, None).map_err(vk_error("allocate shared memory"))
        })?;
        let info = vk::MemoryGetFdInfoKHR::default().memory(image.memory).handle_type(handle);
        match unsafe { memory_fd.get_memory_fd(&info) } {
            Ok(fd) => Ok((image, size, fd)),
            Err(error) => {
                self.destroy_image(image);
                Err(vk_error("export shared memory")(error))
            }
        }
    }

    /// a colour image in a buffer of the display's kernel driver, its rows
    /// `pitch` bytes long. takes the descriptor.
    #[cfg(not(target_os = "android"))]
    pub(crate) fn plane_image(&self, (width, height): (u32, u32), file: std::os::fd::OwnedFd, pitch: u32) -> Result<Image, String> {
        use std::os::fd::{AsRawFd, IntoRawFd};
        let memory_fd = self.memory_fd.as_ref().ok_or("no external memory")?;
        let handle = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;
        let mut properties = vk::MemoryFdPropertiesKHR::default();
        unsafe { memory_fd.get_memory_fd_properties(handle, file.as_raw_fd(), &mut properties) }.map_err(vk_error("read a display buffer's properties"))?;
        self.external_image((width, height), None, |image| unsafe {
            let layout = self.device.get_image_subresource_layout(image, vk::ImageSubresource::default().aspect_mask(vk::ImageAspectFlags::COLOR));
            if layout.offset != 0 || layout.row_pitch != pitch as u64 {
                return Err(format!("a display buffer's rows of {pitch} bytes don't fit Vulkan's of {}", layout.row_pitch));
            }
            let requirements = self.device.get_image_memory_requirements(image);
            let bits = properties.memory_type_bits & requirements.memory_type_bits;
            let kind = (0..self.memory.memory_type_count).find(|&i| bits & (1 << i) != 0).ok_or("no memory type for a display buffer")?;
            let mut import = vk::ImportMemoryFdInfoKHR::default().handle_type(handle).fd(file.as_raw_fd());
            let info = vk::MemoryAllocateInfo::default().allocation_size(requirements.size).memory_type_index(kind).push_next(&mut import);
            let memory = self.device.allocate_memory(&info, None).map_err(vk_error("take in a display buffer"))?;
            // Vulkan's from here on
            let _ = file.into_raw_fd();
            Ok(memory)
        })
    }

    /// a colour image in a new hardware buffer, which GL takes in through an
    /// EGL image. Turnip doesn't know the layout of Samsung's on Android 17,
    /// there the memory goes under an image of ours in plain rows.
    #[cfg(target_os = "android")]
    pub(crate) fn buffer_image(&self, (width, height): (u32, u32)) -> Result<(Image, HardwareBuffer), String> {
        let loader = self.hardware_buffers.as_ref().ok_or("no hardware buffers")?;
        let buffer = HardwareBuffer::new(width, height, self.turnip)?;
        let mut format = vk::AndroidHardwareBufferFormatPropertiesANDROID::default();
        let mut properties = vk::AndroidHardwareBufferPropertiesANDROID::default().push_next(&mut format);
        unsafe { loader.get_android_hardware_buffer_properties(buffer.0, &mut properties) }.map_err(vk_error("read a hardware buffer's properties"))?;
        let (size, bits) = (properties.allocation_size, properties.memory_type_bits);
        if format.format != vk::Format::R8G8B8A8_UNORM {
            return Err(format!("a hardware buffer in format {} rather than rgba8", format.format.as_raw()));
        }
        let kind = (0..self.memory.memory_type_count).find(|&i| bits & (1 << i) != 0).ok_or("no memory type for a hardware buffer")?;
        if self.turnip {
            let stride = buffer.stride()?;
            let image = self.external_image((stride, height), None, |image| unsafe {
                let layout = self.device.get_image_subresource_layout(image, vk::ImageSubresource::default().aspect_mask(vk::ImageAspectFlags::COLOR));
                if layout.offset != 0 || layout.row_pitch != stride as u64 * 4 || layout.row_pitch * height as u64 > size {
                    return Err(format!("a hardware buffer's rows of {stride} pixels don't fit Vulkan's of {} bytes", layout.row_pitch));
                }
                let mut import = vk::ImportAndroidHardwareBufferInfoANDROID::default().buffer(buffer.0);
                let info = vk::MemoryAllocateInfo::default().allocation_size(size).memory_type_index(kind).push_next(&mut import);
                self.device.allocate_memory(&info, None).map_err(vk_error("take in a hardware buffer"))
            })?;
            return Ok((image, buffer));
        }
        let image = self.external_image((width, height), Some(vk::ExternalMemoryHandleTypeFlags::ANDROID_HARDWARE_BUFFER_ANDROID), |image| unsafe {
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let mut import = vk::ImportAndroidHardwareBufferInfoANDROID::default().buffer(buffer.0);
            let info = vk::MemoryAllocateInfo::default().allocation_size(size).memory_type_index(kind).push_next(&mut dedicated).push_next(&mut import);
            self.device.allocate_memory(&info, None).map_err(vk_error("take in a hardware buffer"))
        })?;
        Ok((image, buffer))
    }

    /// a semaphore whose signal goes out as a sync file, or which waits for
    /// one.
    pub(crate) fn sync_semaphore(&self) -> Result<vk::Semaphore, String> {
        let mut export = vk::ExportSemaphoreCreateInfo::default().handle_types(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
        unsafe { self.device.create_semaphore(&vk::SemaphoreCreateInfo::default().push_next(&mut export), None) }.map_err(vk_error("create a semaphore"))
    }

    /// the sync file of a signal submitted on the semaphore, -1 for one
    /// already signalled.
    pub(crate) fn sync_file(&self, semaphore: vk::Semaphore) -> Result<i32, String> {
        let semaphore_fd = self.semaphore_fd.as_ref().ok_or("no external semaphores")?;
        let info = vk::SemaphoreGetFdInfoKHR::default().semaphore(semaphore).handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
        unsafe { semaphore_fd.get_semaphore_fd(&info) }.map_err(vk_error("export a sync file"))
    }

    /// the next wait on the semaphore waiting for the sync file instead,
    /// which it takes. -1 is one already signalled.
    #[cfg(target_os = "android")]
    pub(crate) fn wait_for_sync_file(&self, semaphore: vk::Semaphore, fd: i32) -> Result<(), String> {
        let semaphore_fd = self.semaphore_fd.as_ref().ok_or("no external semaphores")?;
        let info = vk::ImportSemaphoreFdInfoKHR::default()
            .semaphore(semaphore)
            .flags(vk::SemaphoreImportFlags::TEMPORARY)
            .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD)
            .fd(fd);
        unsafe { semaphore_fd.import_semaphore_fd(&info) }.map_err(vk_error("take in a sync file"))
    }

    /// a semaphore GL takes in through a file descriptor, and the descriptor.
    pub(crate) fn shared_semaphore(&self) -> Result<(vk::Semaphore, i32), String> {
        let semaphore_fd = self.semaphore_fd.as_ref().ok_or("no external semaphores")?;
        let handle = vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD;
        let mut export = vk::ExportSemaphoreCreateInfo::default().handle_types(handle);
        unsafe {
            let semaphore = self.device.create_semaphore(&vk::SemaphoreCreateInfo::default().push_next(&mut export), None).map_err(vk_error("create a shared semaphore"))?;
            match semaphore_fd.get_semaphore_fd(&vk::SemaphoreGetFdInfoKHR::default().semaphore(semaphore).handle_type(handle)) {
                Ok(fd) => Ok((semaphore, fd)),
                Err(error) => {
                    self.device.destroy_semaphore(semaphore, None);
                    Err(vk_error("export a semaphore")(error))
                }
            }
        }
    }

    pub(crate) fn transition(&self, command: vk::CommandBuffer, image: &mut Image, to: vk::ImageLayout) {
        if image.layout == to {
            return;
        }
        let range = vk::ImageSubresourceRange::default().aspect_mask(aspect(image.format)).level_count(image.levels).layer_count(image.layers);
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

    /// after a copy into a picture, for the draws that read it: whatever else
    /// does has a barrier before it.
    pub(crate) fn copied(&self, command: vk::CommandBuffer) {
        let barrier = vk::MemoryBarrier::default().src_access_mask(vk::AccessFlags::MEMORY_WRITE).dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE);
        unsafe { self.device.cmd_pipeline_barrier(command, vk::PipelineStageFlags::ALL_COMMANDS, PICTURE_STAGES, vk::DependencyFlags::empty(), &[barrier], &[], &[]) };
    }

    pub(crate) fn barrier(&self, command: vk::CommandBuffer) {
        let barrier = vk::MemoryBarrier::default().src_access_mask(vk::AccessFlags::MEMORY_WRITE).dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE);
        unsafe { self.device.cmd_pipeline_barrier(command, vk::PipelineStageFlags::ALL_COMMANDS, vk::PipelineStageFlags::ALL_COMMANDS, vk::DependencyFlags::empty(), &[barrier], &[], &[]) };
    }

    #[cfg(test)]
    pub(crate) fn read(&self, image: &mut Image, bytes_per_pixel: u32) -> Result<Vec<u8>, String> {
        let aspect = if aspect(image.format).contains(vk::ImageAspectFlags::DEPTH) { vk::ImageAspectFlags::DEPTH } else { vk::ImageAspectFlags::COLOR };
        Ok(self.read_aspects(image, &[(aspect, bytes_per_pixel)])?.remove(0))
    }

    /// the copies of each aspect, one after another, recorded into command;
    /// the bytes each takes back.
    pub(crate) fn record_read(&self, command: vk::CommandBuffer, image: &mut Image, aspects: &[(vk::ImageAspectFlags, u32)], staging: &Buffer) -> Vec<u64> {
        let (width, height) = image.extent;
        self.record_read_rect(command, image, (0, 0, width, height), aspects, staging)
    }

    /// copies of a rectangle of each aspect, one after another, recorded into command.
    pub(crate) fn record_read_rect(&self, command: vk::CommandBuffer, image: &mut Image, (x, y, width, height): (u32, u32, u32, u32), aspects: &[(vk::ImageAspectFlags, u32)], staging: &Buffer) -> Vec<u64> {
        let sizes: Vec<u64> = aspects.iter().map(|&(_, bytes_per_pixel)| (width * height * bytes_per_pixel).next_multiple_of(4) as u64).collect();
        if image.layout == vk::ImageLayout::GENERAL {
            self.barrier(command);
        } else {
            self.transition(command, image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
        }
        let mut offset = 0;
        let regions: Vec<vk::BufferImageCopy> = aspects
            .iter()
            .zip(&sizes)
            .map(|(&(aspect, _), &size)| {
                let region = vk::BufferImageCopy::default()
                    .buffer_offset(offset)
                    .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(aspect).layer_count(1))
                    .image_offset(vk::Offset3D { x: x as i32, y: y as i32, z: 0 })
                    .image_extent(vk::Extent3D { width, height, depth: 1 });
                offset += size;
                region
            })
            .collect();
        unsafe {
            self.device.cmd_copy_image_to_buffer(command, image.image, image.layout, staging.buffer, &regions);
            let host = vk::MemoryBarrier::default().src_access_mask(vk::AccessFlags::TRANSFER_WRITE).dst_access_mask(vk::AccessFlags::HOST_READ);
            self.device.cmd_pipeline_barrier(command, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::HOST, vk::DependencyFlags::empty(), &[host], &[], &[]);
        }
        sizes
    }

    /// what the GPU wrote to a buffer made to be read by the CPU.
    pub(crate) fn seen(&self, staging: &Buffer) {
        if staging.incoherent {
            let range = vk::MappedMemoryRange::default().memory(staging.memory).size(vk::WHOLE_SIZE);
            if let Err(error) = unsafe { self.device.invalidate_mapped_memory_ranges(&[range]) } {
                log::error!("Vulkan could not read a buffer back, {error}");
            }
        }
    }

    /// what record_read left in staging, once the GPU is past it.
    pub(crate) fn unpack(&self, staging: &Buffer, extent: (u32, u32), aspects: &[(vk::ImageAspectFlags, u32)], sizes: &[u64]) -> Vec<Vec<u8>> {
        let mut offset = 0;
        self.seen(staging);
        aspects
            .iter()
            .zip(sizes)
            .map(|(&(_, bytes_per_pixel), &size)| {
                let at = offset as usize;
                offset += size;
                unsafe { std::slice::from_raw_parts(staging.mapped.add(at), (extent.0 * extent.1 * bytes_per_pixel) as usize) }.to_vec()
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn read_aspects(&self, image: &mut Image, aspects: &[(vk::ImageAspectFlags, u32)]) -> Result<Vec<Vec<u8>>, String> {
        let (width, height) = image.extent;
        let total: u64 = aspects.iter().map(|&(_, bytes_per_pixel)| (width * height * bytes_per_pixel).next_multiple_of(4) as u64).sum();
        let staging = self.readback(total)?;
        let mut sizes = Vec::new();
        let read = self.now(|command| sizes = self.record_read(command, image, aspects, &staging));
        let bytes = read.map(|_| self.unpack(&staging, (width, height), aspects, &sizes));
        self.destroy_buffer(&staging);
        bytes
    }
}

pub(crate) struct Layout {
    pub(crate) set: vk::DescriptorSetLayout,
    pub(crate) pipeline: vk::PipelineLayout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Baked {
    pub(crate) blend: Option<u32>,
    pub(crate) color_mask: u32,
    pub(crate) depth_only: bool,
    pub(crate) dyn_blend: bool,
}

pub(crate) fn blend_equation(config: u32) -> vk::ColorBlendEquationEXT {
    let factor = |raw: u32| FACTORS.get((raw & 0xF) as usize).copied().unwrap_or(vk::BlendFactor::ONE);
    let equation = |raw: u32| EQUATIONS.get((raw & 7) as usize).copied().unwrap_or(vk::BlendOp::ADD);
    vk::ColorBlendEquationEXT::default()
        .color_blend_op(equation(config))
        .alpha_blend_op(equation(config >> 8))
        .src_color_blend_factor(factor(config >> 16))
        .dst_color_blend_factor(factor(config >> 20))
        .src_alpha_blend_factor(factor(config >> 24))
        .dst_alpha_blend_factor(factor(config >> 28))
}

pub(crate) const SAMPLERS: u32 = 16;
pub(crate) const SHADOW: u32 = 7;
pub(crate) const DRAW: u32 = 8;
pub(crate) const TABLES: u32 = 9;
pub(crate) const SHADING: u32 = 10;
pub(crate) const VERTEX_STRIDE: u32 = 96;

const FACTORS: [vk::BlendFactor; 15] = [
    vk::BlendFactor::ZERO,
    vk::BlendFactor::ONE,
    vk::BlendFactor::SRC_COLOR,
    vk::BlendFactor::ONE_MINUS_SRC_COLOR,
    vk::BlendFactor::DST_COLOR,
    vk::BlendFactor::ONE_MINUS_DST_COLOR,
    vk::BlendFactor::SRC_ALPHA,
    vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
    vk::BlendFactor::DST_ALPHA,
    vk::BlendFactor::ONE_MINUS_DST_ALPHA,
    vk::BlendFactor::CONSTANT_COLOR,
    vk::BlendFactor::ONE_MINUS_CONSTANT_COLOR,
    vk::BlendFactor::CONSTANT_ALPHA,
    vk::BlendFactor::ONE_MINUS_CONSTANT_ALPHA,
    vk::BlendFactor::SRC_ALPHA_SATURATE,
];

const EQUATIONS: [vk::BlendOp; 5] = [vk::BlendOp::ADD, vk::BlendOp::SUBTRACT, vk::BlendOp::REVERSE_SUBTRACT, vk::BlendOp::MIN, vk::BlendOp::MAX];

/// the driver takes clip space's depth as GL has it, -w to w
pub(crate) static GL_DEPTH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// as Caps::scaled, else the vertex shaders make the numbers whole again
pub(crate) static SCALED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// bytes, unsigned bytes and shorts, by how many
pub(crate) const SCALED_FORMATS: [[vk::Format; 4]; 3] = [
    [vk::Format::R8_SSCALED, vk::Format::R8G8_SSCALED, vk::Format::R8G8B8_SSCALED, vk::Format::R8G8B8A8_SSCALED],
    [vk::Format::R8_USCALED, vk::Format::R8G8_USCALED, vk::Format::R8G8B8_USCALED, vk::Format::R8G8B8A8_USCALED],
    [vk::Format::R16_SSCALED, vk::Format::R16G16_SSCALED, vk::Format::R16G16B16_SSCALED, vk::Format::R16G16B16A16_SSCALED],
];
/// a constant of a vertex shader's the pipeline gives, the type and count of
/// the input whose number is in its low byte
pub(crate) const KIND: u32 = 0xE1A7_0000;
/// whether the shaders' constants are push constants, as Device::pushes.
pub(crate) static PUSHES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// the push constants: the vertex program's, then from here the draw's.
pub(crate) const DRAW_AT: u32 = 1664;
const PUSHED: u32 = 4096;

/// the stages copies run in: compute, or drawn where the GPU draws in tiles.
pub(crate) const COPIES: vk::ShaderStageFlags = vk::ShaderStageFlags::from_raw(vk::ShaderStageFlags::COMPUTE.as_raw() | vk::ShaderStageFlags::FRAGMENT.as_raw());

/// the stages that read and write pictures in a pass, vertices made from
/// nothing the GPU wrote.
const PICTURE_STAGES: vk::PipelineStageFlags = vk::PipelineStageFlags::from_raw(
    vk::PipelineStageFlags::FRAGMENT_SHADER.as_raw() | vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS.as_raw() | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS.as_raw() | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT.as_raw(),
);

impl Device {
    pub(crate) fn module(&self, words: &[u32]) -> Result<vk::ShaderModule, String> {
        unsafe { self.device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(words), None) }.map_err(vk_error("create a shader module"))
    }

    pub(crate) fn raster_layout(&self) -> Result<Layout, String> {
        let fragment = vk::ShaderStageFlags::FRAGMENT;
        let binding = |binding: u32, kind: vk::DescriptorType, stages: vk::ShaderStageFlags| vk::DescriptorSetLayoutBinding::default().binding(binding).descriptor_type(kind).descriptor_count(1).stage_flags(stages);
        let mut bindings = Vec::new();
        for unit in 0..7 {
            bindings.push(binding(unit, vk::DescriptorType::SAMPLED_IMAGE, fragment));
            bindings.push(binding(SAMPLERS + unit, vk::DescriptorType::SAMPLER, fragment));
        }
        bindings.push(binding(SHADOW, vk::DescriptorType::STORAGE_IMAGE, fragment));
        bindings.push(binding(DRAW, vk::DescriptorType::UNIFORM_BUFFER, fragment));
        bindings.push(binding(TABLES, vk::DescriptorType::STORAGE_BUFFER, fragment));
        bindings.push(binding(SHADING, vk::DescriptorType::UNIFORM_BUFFER, vk::ShaderStageFlags::VERTEX));
        let flags = if self.push.is_some() { vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR } else { vk::DescriptorSetLayoutCreateFlags::empty() };
        unsafe {
            let set = self.device.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(flags).bindings(&bindings), None).map_err(vk_error("create a descriptor set layout"))?;
            let sets = [set];
            let ranges = [
                vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::VERTEX).size(DRAW_AT),
                vk::PushConstantRange::default().stage_flags(fragment).offset(DRAW_AT).size(PUSHED - DRAW_AT),
            ];
            match self.device.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets).push_constant_ranges(if self.pushes { &ranges } else { &[] }), None) {
                Ok(pipeline) => Ok(Layout { set, pipeline }),
                Err(error) => {
                    self.device.destroy_descriptor_set_layout(set, None);
                    Err(vk_error("create a pipeline layout")(error))
                }
            }
        }
    }

    /// two storage images and 128 bytes of push constants, for compute shaders.
    pub(crate) fn compute_layout(&self) -> Result<Layout, String> {
        // two storage images, or a depth image's depth and stencil read
        // through a sampler, and a buffer written for an image to copy in
        let types = [vk::DescriptorType::STORAGE_IMAGE, vk::DescriptorType::STORAGE_IMAGE, vk::DescriptorType::SAMPLED_IMAGE, vk::DescriptorType::SAMPLED_IMAGE, vk::DescriptorType::SAMPLER, vk::DescriptorType::STORAGE_BUFFER];
        let bindings: Vec<_> = (0..).zip(types).map(|(binding, kind)| vk::DescriptorSetLayoutBinding::default().binding(binding).descriptor_type(kind).descriptor_count(1).stage_flags(COPIES)).collect();
        let flags = if self.push.is_some() { vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR } else { vk::DescriptorSetLayoutCreateFlags::empty() };
        let ranges = [vk::PushConstantRange::default().stage_flags(COPIES).size(128)];
        unsafe {
            let set = self.device.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(flags).bindings(&bindings), None).map_err(vk_error("create a descriptor set layout"))?;
            let sets = [set];
            match self.device.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets).push_constant_ranges(&ranges), None) {
                Ok(pipeline) => Ok(Layout { set, pipeline }),
                Err(error) => {
                    self.device.destroy_descriptor_set_layout(set, None);
                    Err(vk_error("create a pipeline layout")(error))
                }
            }
        }
    }

    pub(crate) fn compute_pipeline(&self, layout: &Layout, module: vk::ShaderModule) -> Result<vk::Pipeline, String> {
        let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
        let info = vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout.pipeline);
        unsafe { self.device.create_compute_pipelines(vk::PipelineCache::null(), &[info], None) }.map(|pipelines| pipelines[0]).map_err(|(_, error)| vk_error("create a compute pipeline")(error))
    }

    /// a triangle over the whole target, no state but the viewport and scissor.
    pub(crate) fn paint_pipeline(&self, layout: &Layout, pass: vk::RenderPass, vertex: vk::ShaderModule, fragment: vk::ShaderModule) -> Result<vk::Pipeline, String> {
        let stages = [(vk::ShaderStageFlags::VERTEX, vertex), (vk::ShaderStageFlags::FRAGMENT, fragment)].map(|(stage, module)| vk::PipelineShaderStageCreateInfo::default().stage(stage).module(module).name(c"main"));
        let input = vk::PipelineVertexInputStateCreateInfo::default();
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default().polygon_mode(vk::PolygonMode::FILL).line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let depth = vk::PipelineDepthStencilStateCreateInfo::default();
        let attachments = [vk::PipelineColorBlendAttachmentState::default().color_write_mask(vk::ColorComponentFlags::RGBA)];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachments);
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
        let info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&input)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&multisample)
            .depth_stencil_state(&depth)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(layout.pipeline)
            .render_pass(pass);
        unsafe { self.device.create_graphics_pipelines(vk::PipelineCache::null(), &[info], None) }.map(|pipelines| pipelines[0]).map_err(|(_, error)| vk_error("create a pipeline")(error))
    }

    pub(crate) fn pass(&self, color: Option<vk::Format>, depth: Option<vk::Format>) -> Result<vk::RenderPass, String> {
        self.pass_loading(color, depth, [vk::AttachmentLoadOp::LOAD; 2])
    }

    pub(crate) fn pass_loading(&self, color: Option<vk::Format>, depth: Option<vk::Format>, loads: [vk::AttachmentLoadOp; 2]) -> Result<vk::RenderPass, String> {
        self.pass_with_ops(color, depth, loads, [vk::AttachmentStoreOp::STORE; 2])
    }

    pub(crate) fn pass_with_ops(&self, color: Option<vk::Format>, depth: Option<vk::Format>, loads: [vk::AttachmentLoadOp; 2], stores: [vk::AttachmentStoreOp; 2]) -> Result<vk::RenderPass, String> {
        let layout = vk::ImageLayout::GENERAL;
        let attachment = |format, layout, load, store| {
            vk::AttachmentDescription::default()
                .format(format)
                .samples(vk::SampleCountFlags::TYPE_1)
                .load_op(load)
                .store_op(store)
                .stencil_load_op(load)
                .stencil_store_op(store)
                .initial_layout(layout)
                .final_layout(layout)
        };
        let mut attachments: Vec<_> = color.map(|color| attachment(color, layout, loads[0], stores[0])).into_iter().collect();
        let colors = [vk::AttachmentReference::default().attachment(0).layout(layout)];
        let depth_reference = vk::AttachmentReference::default().attachment(attachments.len() as u32).layout(layout);
        let mut subpass = vk::SubpassDescription::default().pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS).color_attachments(&colors[..attachments.len()]);
        if let Some(depth) = depth {
            attachments.push(attachment(depth, layout, loads[1], stores[1]));
            subpass = subpass.depth_stencil_attachment(&depth_reference);
        }
        let subpasses = [subpass];
        // what came before is waited on by the stages that read it, and what
        // comes after has its own waits: a GPU that draws in tiles then works
        // out this pass's vertices while the one before is still being drawn
        let all = vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE;
        let dependencies = [
            vk::SubpassDependency::default().src_subpass(vk::SUBPASS_EXTERNAL).dst_subpass(0).src_stage_mask(vk::PipelineStageFlags::ALL_COMMANDS).dst_stage_mask(PICTURE_STAGES).src_access_mask(vk::AccessFlags::MEMORY_WRITE).dst_access_mask(all),
            vk::SubpassDependency::default().src_subpass(0).dst_subpass(vk::SUBPASS_EXTERNAL).src_stage_mask(PICTURE_STAGES).dst_stage_mask(vk::PipelineStageFlags::BOTTOM_OF_PIPE).src_access_mask(vk::AccessFlags::MEMORY_WRITE),
        ];
        let info = vk::RenderPassCreateInfo::default().attachments(&attachments).subpasses(&subpasses).dependencies(&dependencies);
        unsafe { self.device.create_render_pass(&info, None) }.map_err(vk_error("create a render pass"))
    }

    pub(crate) fn framebuffer(&self, pass: vk::RenderPass, views: &[vk::ImageView], (width, height): (u32, u32)) -> Result<vk::Framebuffer, String> {
        let info = vk::FramebufferCreateInfo::default().render_pass(pass).attachments(views).width(width).height(height).layers(1);
        unsafe { self.device.create_framebuffer(&info, None) }.map_err(vk_error("create a framebuffer"))
    }

    pub(crate) fn pipeline(&self, cache: vk::PipelineCache, layout: &Layout, pass: vk::RenderPass, vertex: vk::ShaderModule, fragment: vk::ShaderModule, baked: Baked, inputs: (&[vk::VertexInputBindingDescription], &[vk::VertexInputAttributeDescription], [u8; 16])) -> Result<vk::Pipeline, String> {
        if self.dynamic.is_none() {
            return Err("the driver has no extended dynamic state".into());
        }
        let kinds: Vec<u8> = inputs.2.iter().flat_map(|&kind| u32::from(kind).to_le_bytes()).collect();
        let entries: Vec<_> = (0..16).map(|slot| vk::SpecializationMapEntry::default().constant_id(slot).offset(slot * 4).size(4)).collect();
        // none of it where the shaders read none: drivers go by it when they
        // look for a shader compiled before
        let special = if self.caps.scaled { vk::SpecializationInfo::default() } else { vk::SpecializationInfo::default().map_entries(&entries).data(&kinds) };
        let stages = [
            vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::VERTEX).module(vertex).name(c"main").specialization_info(&special),
            vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::FRAGMENT).module(fragment).name(c"main"),
        ];
        let input = vk::PipelineVertexInputStateCreateInfo::default().vertex_binding_descriptions(inputs.0).vertex_attribute_descriptions(inputs.1);
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let mut clip = vk::PipelineViewportDepthClipControlCreateInfoEXT::default().negative_one_to_one(true);
        let mut viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
        if self.caps.clip_control {
            viewport = viewport.push_next(&mut clip);
        }
        let raster = vk::PipelineRasterizationStateCreateInfo::default().polygon_mode(vk::PolygonMode::FILL).line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let depth = vk::PipelineDepthStencilStateCreateInfo::default();
        let factor = |raw: u32| FACTORS.get((raw & 0xF) as usize).copied().unwrap_or(vk::BlendFactor::ONE);
        let equation = |raw: u32| EQUATIONS.get((raw & 7) as usize).copied().unwrap_or(vk::BlendOp::ADD);
        let mut attachment = vk::PipelineColorBlendAttachmentState::default().color_write_mask(vk::ColorComponentFlags::from_raw(baked.color_mask & 0xF));
        if let Some(config) = baked.blend {
            attachment = attachment
                .blend_enable(true)
                .color_blend_op(equation(config))
                .alpha_blend_op(equation(config >> 8))
                .src_color_blend_factor(factor(config >> 16))
                .dst_color_blend_factor(factor(config >> 20))
                .src_alpha_blend_factor(factor(config >> 24))
                .dst_alpha_blend_factor(factor(config >> 28));
        }
        let attachments = [attachment];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachments[..usize::from(!baked.depth_only)]);
        let mut states = vec![
            vk::DynamicState::VIEWPORT,
            vk::DynamicState::SCISSOR,
            vk::DynamicState::BLEND_CONSTANTS,
            vk::DynamicState::STENCIL_COMPARE_MASK,
            vk::DynamicState::STENCIL_WRITE_MASK,
            vk::DynamicState::STENCIL_REFERENCE,
            vk::DynamicState::CULL_MODE_EXT,
            vk::DynamicState::FRONT_FACE_EXT,
            vk::DynamicState::DEPTH_TEST_ENABLE_EXT,
            vk::DynamicState::DEPTH_WRITE_ENABLE_EXT,
            vk::DynamicState::DEPTH_COMPARE_OP_EXT,
            vk::DynamicState::STENCIL_TEST_ENABLE_EXT,
            vk::DynamicState::STENCIL_OP_EXT,
            vk::DynamicState::VERTEX_INPUT_BINDING_STRIDE_EXT,
        ];
        if baked.dyn_blend && self.caps.dynamic_blend && !baked.depth_only {
            states.push(vk::DynamicState::COLOR_BLEND_ENABLE_EXT);
            states.push(vk::DynamicState::COLOR_BLEND_EQUATION_EXT);
            states.push(vk::DynamicState::COLOR_WRITE_MASK_EXT);
        }
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&states);
        if self.caps.pipeline_library {
            return self.linked(cache, layout, pass, &stages, (&input, &assembly, &viewport, &raster, &multisample, &depth, &blend, &dynamic));
        }
        let info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&input)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&multisample)
            .depth_stencil_state(&depth)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(layout.pipeline)
            .render_pass(pass);
        unsafe { self.device.create_graphics_pipelines(cache, &[info], None) }.map(|pipelines| pipelines[0]).map_err(|(_, error)| vk_error("create a pipeline")(error))
    }

    /// the same out of its two shaders each compiled by itself, which the
    /// driver keeps for every other pipeline with one of them
    #[allow(clippy::type_complexity)]
    fn linked(&self, cache: vk::PipelineCache, layout: &Layout, pass: vk::RenderPass, stages: &[vk::PipelineShaderStageCreateInfo; 2], (input, assembly, viewport, raster, multisample, depth, blend, dynamic): (&vk::PipelineVertexInputStateCreateInfo, &vk::PipelineInputAssemblyStateCreateInfo, &vk::PipelineViewportStateCreateInfo, &vk::PipelineRasterizationStateCreateInfo, &vk::PipelineMultisampleStateCreateInfo, &vk::PipelineDepthStencilStateCreateInfo, &vk::PipelineColorBlendStateCreateInfo, &vk::PipelineDynamicStateCreateInfo)) -> Result<vk::Pipeline, String> {
        use vk::GraphicsPipelineLibraryFlagsEXT as Part;
        let make = |info: vk::GraphicsPipelineCreateInfo| unsafe { self.device.create_graphics_pipelines(cache, &[info.layout(layout.pipeline)], None) }.map(|pipelines| pipelines[0]).map_err(|(_, error)| vk_error("create a pipeline")(error));
        let part = |flags: Part, info: vk::GraphicsPipelineCreateInfo| {
            let mut kind = vk::GraphicsPipelineLibraryCreateInfoEXT::default().flags(flags);
            make(vk::GraphicsPipelineCreateInfo { flags: vk::PipelineCreateFlags::LIBRARY_KHR, p_next: std::ptr::from_mut(&mut kind).cast(), render_pass: pass, p_dynamic_state: dynamic, ..info })
        };
        let parts = [
            part(Part::VERTEX_INPUT_INTERFACE | Part::PRE_RASTERIZATION_SHADERS, vk::GraphicsPipelineCreateInfo::default().stages(&stages[..1]).vertex_input_state(input).input_assembly_state(assembly).viewport_state(viewport).rasterization_state(raster)),
            part(Part::FRAGMENT_SHADER, vk::GraphicsPipelineCreateInfo::default().stages(&stages[1..]).depth_stencil_state(depth).multisample_state(multisample)),
            part(Part::FRAGMENT_OUTPUT_INTERFACE, vk::GraphicsPipelineCreateInfo::default().color_blend_state(blend).multisample_state(multisample)),
        ];
        let made: Vec<vk::Pipeline> = parts.iter().flatten().copied().collect();
        let whole = parts.into_iter().collect::<Result<Vec<_>, _>>().and_then(|parts| {
            let mut libraries = vk::PipelineLibraryCreateInfoKHR::default().libraries(&parts);
            make(vk::GraphicsPipelineCreateInfo::default().push_next(&mut libraries))
        });
        match whole {
            Ok(whole) => _ = self.parts.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(whole, made),
            Err(_) => made.into_iter().for_each(|part| unsafe { self.device.destroy_pipeline(part, None) }),
        }
        whole
    }

    /// lets go of a pipeline that no draw uses any more, its parts with it
    pub(crate) fn destroy_pipeline(&self, pipeline: vk::Pipeline) {
        let parts = self.parts.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&pipeline);
        for pipeline in std::iter::once(pipeline).chain(parts.into_iter().flatten()) {
            unsafe { self.device.destroy_pipeline(pipeline, None) };
        }
    }
}

pub(crate) fn triangles_input() -> (Vec<vk::VertexInputBindingDescription>, Vec<vk::VertexInputAttributeDescription>) {
    let bindings = vec![vk::VertexInputBindingDescription::default().binding(0).stride(VERTEX_STRIDE).input_rate(vk::VertexInputRate::VERTEX)];
    let attributes = (0..6).map(|location| vk::VertexInputAttributeDescription::default().location(location).binding(0).format(vk::Format::R32G32B32A32_SFLOAT).offset(location * 16)).collect();
    (bindings, attributes)
}

/// the shadow map as Vulkan's GLSL has it, with a stand-in for
/// imageAtomicCompSwap, which naga cannot read: `swapped` puts the atomic in.
pub(crate) const SHADOW_MAP: &str = "layout(set = 0, binding = 7, r32ui) uniform uimage2D shadow_map;
uint shadow_swap(ivec2 at, uint old, uint next) {
    imageStore(shadow_map, at, uvec4(next));
    return old;
}";

pub(crate) fn spirv(stage: naga::ShaderStage, source: &str) -> Result<Vec<u32>, String> {
    use naga::back::spv;
    use naga::front::glsl;
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    let swaps = source.contains("shadow_swap(");
    let run = || -> Result<Vec<u32>, String> {
        let module = glsl::Frontend::default().parse(&glsl::Options::from(stage), source).map_err(|errors| errors.emit_to_string(source))?;
        let info = Validator::new(ValidationFlags::all(), Capabilities::all()).validate(&module).map_err(|error| error.emit_to_string(source))?;
        // names find the stand-in, then go
        let flags = if swaps { spv::WriterFlags::DEBUG } else { spv::WriterFlags::empty() };
        let options = spv::Options { lang_version: (1, 0), flags, force_loop_bounding: false, ..spv::Options::default() };
        let pipeline = spv::PipelineOptions { shader_stage: stage, entry_point: "main".into() };
        spv::write_vec(&module, &info, &options, Some(&pipeline)).map_err(|error| error.to_string())
    };
    let words = std::panic::catch_unwind(run).unwrap_or_else(|_| Err("naga panicked".to_owned()))?;
    let words = if swaps { swapped(words)? } else { words };
    let words = if source.contains("in vec4 raw_") { kinds(words) } else { words };
    let Some(full) = source.lines().find_map(|line| line.strip_prefix("// half but for")) else { return Ok(words) };
    Ok(relaxed(words, &full.split_whitespace().filter_map(|location| location.parse().ok()).collect::<Vec<_>>()))
}

/// SPIR-V's instructions: where each starts, its opcode and its words.
fn instructions(words: &[u32]) -> Vec<(usize, u32, &[u32])> {
    let mut out = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let count = (words[at] >> 16).max(1) as usize;
        out.push((at, words[at] & 0xFFFF, &words[at..(at + count).min(words.len())]));
        at += count;
    }
    out
}

/// the constants of KIND made ones the pipeline gives, which naga can't write.
fn kinds(mut words: Vec<u32>) -> Vec<u32> {
    let list = instructions(&words);
    let found: Vec<(usize, u32, u32)> = list.iter().filter(|(_, op, w)| *op == 43 && w.len() == 4 && w[3] & !0xF == KIND).map(|&(at, _, w)| (at, w[2], w[3] & 0xF)).collect();
    let Some(&(decorations, ..)) = list.iter().find(|(_, op, _)| *op == 71) else { return words };
    for &(at, ..) in &found {
        words[at] = 4 << 16 | 50;
    }
    words.splice(decorations..decorations, found.into_iter().flat_map(|(_, id, slot)| [4 << 16 | 71, id, 1, slot]));
    words
}

/// the id an OpName gives a name to.
fn named(words: &[u32], name: &str) -> Option<u32> {
    instructions(words).into_iter().find_map(|(_, op, w)| {
        let bytes: Vec<u8> = w.get(2..)?.iter().flat_map(|word| word.to_le_bytes()).collect();
        (op == 5 && bytes.split(|&b| b == 0).next() == Some(name.as_bytes())).then_some(w[1])
    })
}

/// a fragment shader's colors marked to be worked out at half precision, as
/// GL's `mediump` has them, which naga leaves out: all but what comes from
/// the inputs at `full`'s locations and the pixel's place, until a texture
/// is read with it.
pub(crate) fn relaxed(words: Vec<u32>, full: &[u32]) -> Vec<u32> {
    use std::collections::{HashMap, HashSet};
    let list = instructions(&words);
    let mut floats = HashSet::new();
    let mut tainted = HashSet::new();
    let mut builtins = HashSet::new();
    for &(_, op, w) in &list {
        match op {
            22 if w[2] == 32 => drop(floats.insert(w[1])),
            23 if floats.contains(&w[2]) => drop(floats.insert(w[1])),
            71 if w[2] == 11 => drop((builtins.insert(w[1]), tainted.insert(w[1]))),
            71 if w[2] == 30 && full.contains(&w[3]) => drop(tainted.insert(w[1])),
            _ => {}
        }
    }
    let outputs: Vec<u32> = list.iter().filter(|(_, op, w)| *op == 59 && w[3] == 3 && !builtins.contains(&w[2])).map(|(_, _, w)| w[2]).collect();
    // a location is an output's as well as an input's
    outputs.iter().for_each(|output| drop(tainted.remove(output)));
    let mut parameters: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut function = 0;
    for &(_, op, w) in &list {
        match op {
            54 => function = w[2],
            55 => parameters.entry(function).or_default().push(w[2]),
            _ => {}
        }
    }
    // what a pointer into a variable points into
    let bases: HashMap<u32, u32> = list.iter().filter(|(_, op, _)| matches!(op, 65 | 66)).map(|(_, _, w)| (w[2], w[3])).collect();
    let mut before = usize::MAX;
    while before != tainted.len() {
        before = tainted.len();
        for &(_, op, w) in &list {
            match op {
                54 => function = w[2],
                62 if tainted.contains(&w[2]) => {
                    let mut pointer = w[1];
                    while let Some(&base) = bases.get(&pointer) {
                        pointer = base;
                    }
                    if !outputs.contains(&pointer) {
                        tainted.insert(pointer);
                    }
                }
                57 => {
                    for (&argument, &parameter) in w[4..].iter().zip(parameters.get(&w[3]).map_or(&[][..], Vec::as_slice)) {
                        if tainted.contains(&argument) {
                            tainted.insert(parameter);
                        }
                    }
                    if tainted.contains(&w[3]) {
                        tainted.insert(w[2]);
                    }
                }
                254 if tainted.contains(&w[1]) => drop(tainted.insert(function)),
                12 | 61 | 65 | 66 | 77..=84 | 109..=191 | 194..=215 | 245 if w[3..].iter().any(|id| tainted.contains(id)) => drop(tainted.insert(w[2])),
                _ => {}
            }
        }
    }
    let half = list.iter().filter(|&&(_, op, w)| {
        let packs = op == 12 && (54..=64).contains(&w[4]);
        matches!(op, 12 | 57 | 61 | 77..=84 | 87..=98 | 111 | 112 | 127 | 129 | 131 | 133 | 136 | 140..=148 | 169 | 245) && !packs && floats.contains(&w[1]) && !tainted.contains(&w[2])
    });
    let marks = half.map(|(_, _, w)| w[2]).chain(outputs.iter().copied()).flat_map(|id| [3 << 16 | 71, id, 0]);
    let at = list.iter().find(|(_, op, _)| matches!(op, 19..=39 | 71 | 72)).map_or(words.len(), |&(at, ..)| at);
    let mut out = words[..at].to_vec();
    out.extend(marks);
    out.extend_from_slice(&words[at..]);
    out
}

/// shadow_swap's stand-in body swapped for an atomic compare and exchange on
/// the shadow map, and the debug names dropped.
fn swapped(words: Vec<u32>) -> Result<Vec<u32>, String> {
    let list = instructions(&words);
    // a program that writes no shadows only loses its names
    let Some((function, image)) = named(&words, "shadow_swap").zip(named(&words, "shadow_map")) else {
        let mut out = words[..5].to_vec();
        for &(_, op, w) in &list {
            if !matches!(op, 2..=8 | 317 | 330) {
                out.extend_from_slice(w);
            }
        }
        return Ok(out);
    };
    let start = list.iter().position(|&(_, op, w)| op == 54 && w.get(2) == Some(&function)).ok_or("no shadow_swap function")?;
    let uint = list[start].2[1];
    let params: Vec<u32> = list[start + 1..].iter().take_while(|&&(_, op, _)| op == 55).map(|&(_, _, w)| w[2]).collect();
    let [at, old, next] = params[..] else { return Err("shadow_swap's parameters".to_owned()) };
    let label = list.get(start + 1 + 3).filter(|&&(_, op, _)| op == 248).ok_or("shadow_swap's label")?.2[1];
    let end = start + list[start..].iter().position(|&(_, op, _)| op == 56).ok_or("shadow_swap's end")?;
    let first_function = list.iter().position(|&(_, op, _)| op == 54).ok_or("no functions")?;
    let mut bound = words[3];
    let mut fresh = || {
        bound += 1;
        bound - 1
    };
    let (pointer, zero, device, texel, seen) = (fresh(), fresh(), fresh(), fresh(), fresh());
    let mut out = words[..5].to_vec();
    for (index, &(_, op, w)) in list.iter().enumerate() {
        if index == first_function {
            out.extend([4 << 16 | 32, pointer, 11, uint]);
            out.extend([4 << 16 | 43, uint, zero, 0]);
            out.extend([4 << 16 | 43, uint, device, 1]);
        }
        if index > start + 4 && index < end {
            continue;
        }
        if matches!(op, 2..=8 | 317 | 330) {
            continue;
        }
        out.extend_from_slice(w);
        if index == start + 4 {
            debug_assert_eq!(w[1], label);
            out.extend([6 << 16 | 60, pointer, texel, image, at, zero]);
            out.extend([9 << 16 | 230, uint, seen, texel, device, zero, zero, next, old]);
            out.extend([2 << 16 | 254, seen]);
        }
    }
    out[3] = bound;
    Ok(out)
}

/// whether memory ran out for an allocation since the last look.
pub(crate) static SHORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// whether a driver chosen did not load or another drew in its place.
pub(crate) static FELL_BACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// the driver's folder chosen as the draws went to Vulkan, none for the
/// system's, over ZAKURO_VULKAN_DRIVER.
pub(crate) static DRIVER: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();

/// the system's Vulkan loader, or the driver in the folder chosen or
/// ZAKURO_VULKAN_DRIVER names, as adrenotools packs them: meta.json naming
/// the library beside it; and that library.
fn entry() -> Result<(ash::Entry, Option<std::path::PathBuf>), String> {
    let chosen = match DRIVER.get() {
        Some(driver) => driver.clone(),
        None => std::env::var_os("ZAKURO_VULKAN_DRIVER").map(Into::into),
    };
    if let Some(folder) = chosen {
        let folder = folder.as_path();
        match driver(folder) {
            Ok(loaded) => return Ok(loaded),
            Err(error) => {
                log::error!("the Vulkan driver in {} did not load, the system's instead: {error}", folder.display());
                FELL_BACK.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    Ok((unsafe { ash::Entry::load() }.map_err(|e| format!("no Vulkan loader, {e}"))?, None))
}

fn driver(folder: &std::path::Path) -> Result<(ash::Entry, Option<std::path::PathBuf>), String> {
    let meta = std::fs::read_to_string(folder.join("meta.json")).map_err(|error| format!("no meta.json, {error}"))?;
    let meta: serde_json::Value = serde_json::from_str(&meta).map_err(|error| format!("meta.json, {error}"))?;
    let library = meta["libraryName"].as_str().ok_or("meta.json names no libraryName")?;
    let get = open_driver(folder, library)?;
    log::info!("Vulkan driver {} {} from {}", meta["name"].as_str().unwrap_or(library), meta["driverVersion"].as_str().unwrap_or(""), folder.display());
    // SAFETY: the driver's own, which stays loaded
    Ok((unsafe { ash::Entry::from_static_fn(ash::StaticFn { get_instance_proc_addr: get }) }, Some(folder.join(library))))
}

/// the library the function is in.
fn library_of(function: *const std::ffi::c_void) -> Option<std::path::PathBuf> {
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    if unsafe { libc::dladdr(function, &mut info) } == 0 || info.dli_fname.is_null() {
        return None;
    }
    let path = unsafe { std::ffi::CStr::from_ptr(info.dli_fname) }.to_string_lossy().into_owned();
    std::fs::canonicalize(path).ok()
}

/// on Android through libadrenotools where the app carries it, which loads
/// the driver for a private copy of the system's loader, else as a HAL module.
#[cfg(target_os = "android")]
fn open_driver(folder: &std::path::Path, library: &str) -> Result<vk::PFN_vkGetInstanceProcAddr, String> {
    match adrenotools(folder, library) {
        Ok(get) => return Ok(get),
        Err(error) => log::info!("the Vulkan driver not through adrenotools, {error}"),
    }
    hal_module(&folder.join(library))
}

#[cfg(not(target_os = "android"))]
fn open_driver(folder: &std::path::Path, library: &str) -> Result<vk::PFN_vkGetInstanceProcAddr, String> {
    // SAFETY: a driver's initializers are what loading it takes
    let library = unsafe { libloading::Library::new(folder.join(library)) }.map_err(|error| error.to_string())?;
    let get = [&b"vk_icdGetInstanceProcAddr\0"[..], b"vkGetInstanceProcAddr\0"]
        .iter()
        .find_map(|name| unsafe { library.get::<vk::PFN_vkGetInstanceProcAddr>(name) }.ok().map(|get| *get))
        .ok_or("no vk_icdGetInstanceProcAddr in the library")?;
    std::mem::forget(library);
    Ok(get)
}

#[cfg(target_os = "android")]
fn adrenotools(folder: &std::path::Path, library: &str) -> Result<vk::PFN_vkGetInstanceProcAddr, String> {
    use std::ffi::{c_char, c_void, CString};
    type Open = unsafe extern "C" fn(i32, i32, *const c_char, *const c_char, *const c_char, *const c_char, *const c_char, *mut *mut c_void) -> *mut c_void;
    const CUSTOM: i32 = 1;
    // SAFETY: libadrenotools and its hooks come with the app
    unsafe {
        let tools = libloading::Library::new("libadrenotools.so").map_err(|error| error.to_string())?;
        let open: Open = *tools.get(b"adrenotools_open_libvulkan\0").map_err(|error| error.to_string())?;
        let hooks = std::env::var("ZAKURO_ADRENOTOOLS_HOOKS").map_err(|_| "no ZAKURO_ADRENOTOOLS_HOOKS, the folder of its hooks")?;
        let text = |text: String| CString::new(text).map_err(|error| error.to_string());
        let (hooks, folder, library) = (text(hooks)?, text(format!("{}/", folder.display()))?, text(library.to_owned())?);
        let vulkan = open(libc::RTLD_NOW | libc::RTLD_LOCAL, CUSTOM, std::ptr::null(), hooks.as_ptr(), folder.as_ptr(), library.as_ptr(), std::ptr::null(), std::ptr::null_mut());
        if vulkan.is_null() {
            return Err(format!("adrenotools could not open Vulkan, hooks in {}", hooks.to_string_lossy()));
        }
        let get = libc::dlsym(vulkan, c"vkGetInstanceProcAddr".as_ptr());
        if get.is_null() {
            return Err("no vkGetInstanceProcAddr from adrenotools".to_owned());
        }
        std::mem::forget(tools);
        Ok(std::mem::transmute::<*mut c_void, vk::PFN_vkGetInstanceProcAddr>(get))
    }
}

/// a driver built for Android's loader, HMI its hw_module_t, opened as the
/// loader opens it.
#[cfg(target_os = "android")]
fn hal_module(path: &std::path::Path) -> Result<vk::PFN_vkGetInstanceProcAddr, String> {
    use std::ffi::{c_char, c_void};
    #[repr(C)]
    struct Module {
        tag: u32,
        versions: u32,
        id: *const c_char,
        name: *const c_char,
        author: *const c_char,
        methods: *const Methods,
    }
    #[repr(C)]
    struct Methods {
        open: unsafe extern "C" fn(*const Module, *const c_char, *mut *const Hal) -> i32,
    }
    #[repr(C)]
    struct Hal {
        tag: u32,
        version: u32,
        module: *const Module,
        reserved: [u64; 12],
        close: *const c_void,
        enumerate_extensions: *const c_void,
        create_instance: *const c_void,
        get_instance_proc_addr: Option<vk::PFN_vkGetInstanceProcAddr>,
    }
    // SAFETY: the module and device as hardware/hwvulkan.h lays them out
    unsafe {
        let library = libloading::Library::new(path).map_err(|error| error.to_string())?;
        let module = *library.get::<*const Module>(b"HMI\0").map_err(|error| error.to_string())?;
        let mut device = std::ptr::null();
        let opened = ((*(*module).methods).open)(module, c"vk0".as_ptr(), &mut device);
        let get = (opened == 0 && !device.is_null()).then(|| (*device).get_instance_proc_addr).flatten().ok_or_else(|| format!("the driver's HAL module did not open, {opened}"))?;
        std::mem::forget(library);
        Ok(get)
    }
}

/// an Android hardware buffer, let go of when dropped.
#[cfg(target_os = "android")]
pub(crate) struct HardwareBuffer(pub(crate) *mut vk::AHardwareBuffer);

#[cfg(target_os = "android")]
#[repr(C)]
struct BufferDesc {
    width: u32,
    height: u32,
    layers: u32,
    format: u32,
    usage: u64,
    stride: u32,
    rfu0: u32,
    rfu1: u64,
}

#[cfg(target_os = "android")]
struct BufferFns {
    allocate: unsafe extern "C" fn(*const BufferDesc, *mut *mut vk::AHardwareBuffer) -> i32,
    release: unsafe extern "C" fn(*mut vk::AHardwareBuffer),
    describe: unsafe extern "C" fn(*const vk::AHardwareBuffer, *mut BufferDesc),
}

#[cfg(target_os = "android")]
fn buffer_fns() -> Result<&'static BufferFns, String> {
    static FNS: std::sync::OnceLock<Result<BufferFns, String>> = std::sync::OnceLock::new();
    FNS.get_or_init(|| unsafe {
        let library = libloading::Library::new("libnativewindow.so").map_err(|error| error.to_string())?;
        let fns = BufferFns {
            allocate: *library.get(b"AHardwareBuffer_allocate\0").map_err(|error| error.to_string())?,
            release: *library.get(b"AHardwareBuffer_release\0").map_err(|error| error.to_string())?,
            describe: *library.get(b"AHardwareBuffer_describe\0").map_err(|error| error.to_string())?,
        };
        std::mem::forget(library);
        Ok(fns)
    })
    .as_ref()
    .map_err(Clone::clone)
}

#[cfg(target_os = "android")]
impl HardwareBuffer {
    fn new(width: u32, height: u32, rows: bool) -> Result<HardwareBuffer, String> {
        // rgba8, sampled and drawn into on the GPU, and now and then read and
        // written on the CPU for one in plain rows
        let usage = 1 << 8 | 1 << 9 | if rows { 2 | 2 << 4 } else { 0 };
        let desc = BufferDesc { width, height, layers: 1, format: 1, usage, stride: 0, rfu0: 0, rfu1: 0 };
        let mut buffer = std::ptr::null_mut();
        match unsafe { (buffer_fns()?.allocate)(&desc, &mut buffer) } {
            0 if !buffer.is_null() => Ok(HardwareBuffer(buffer)),
            error => Err(format!("could not allocate a hardware buffer, {error}")),
        }
    }

    /// the pixels from one row to the next.
    fn stride(&self) -> Result<u32, String> {
        let mut desc = BufferDesc { width: 0, height: 0, layers: 0, format: 0, usage: 0, stride: 0, rfu0: 0, rfu1: 0 };
        // SAFETY: the buffer is ours, allocated in new
        unsafe { (buffer_fns()?.describe)(self.0, &mut desc) };
        Ok(desc.stride)
    }
}

#[cfg(target_os = "android")]
impl Drop for HardwareBuffer {
    fn drop(&mut self) {
        if let Ok(fns) = buffer_fns() {
            // SAFETY: allocated in new, Vulkan and EGL hold their own references
            unsafe { (fns.release)(self.0) };
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_pipeline_cache(self.cache, None);
            self.device.destroy_command_pool(self.pool, None);
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

pub(crate) fn aspect(format: vk::Format) -> vk::ImageAspectFlags {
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
    fn an_inputs_kind_is_the_pipelines_to_give() {
        let source = format!("#version 450\nlayout(location = 3) in vec4 raw_3;\nvec4 whole(vec4 raw, uint kind) {{ return raw * float(kind); }}\nvoid main() {{ gl_Position = whole(raw_3, {}u); }}\n", KIND | 3);
        let words = spirv(naga::ShaderStage::Vertex, &source).unwrap();
        let list = instructions(&words);
        let id = list.iter().find(|(_, op, w)| *op == 50 && w[3] == KIND | 3).map(|(_, _, w)| w[2]).unwrap();
        assert!(list.iter().any(|(_, op, w)| *op == 71 && w[1..] == [id, 1, 3]));
    }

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
