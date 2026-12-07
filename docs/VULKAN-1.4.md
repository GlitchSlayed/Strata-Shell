# Optional Vulkan 1.4 features

Strata currently renders with GLES. The [native Vulkan roadmap](VULKAN-ROADMAP.md) targets Vulkan 1.3 and selects GLES when the device cannot run that baseline. Once the 1.3 renderer can reproduce a scene, the following experiments can use the same scene and change one operation at a time. Each optimization is independent. A device that lacks one continues rendering with the Vulkan 1.3 path.

| Experiment | First Strata workload | Potential gain | Baseline for comparison |
| --- | --- | --- | --- |
| Host image copy | Open the app grid with a cold icon cache, then reveal another page | Fewer staging allocations and transfer submissions for small CPU-decoded images | Batched staging-buffer uploads into device-local atlases |
| Dynamic rendering local read | Apply a custom compositor effect that reads the destination color at the current pixel | Less intermediate image traffic on tile-based GPUs | The same effect using a stored and sampled intermediate |
| Push descriptors | Bind the changing input textures for a blur pass | Less CPU time allocating or updating short-lived descriptor sets | Reused descriptor sets with the same shaders, draws, and image barriers |

## Capability selection

Probe the physical device used by the output. Use the core entry points on an effective Vulkan 1.4 device. On a Vulkan 1.3 device, check the corresponding extension, its dependencies, and the functions and limits the operation needs. Record which path each benchmark actually selected. Keep these choices inside the renderer so toolkit components can use the same draw operations across devices.

### Host image copy

Query `hostImageCopy`, supported destination layouts, and image-format support for `VK_IMAGE_USAGE_HOST_TRANSFER_BIT`. Use a worker to copy small CPU-owned images. Publish an atlas update only after earlier GPU reads of the affected subresource have retired and the new contents are ready to sample. Include the cost of this wait in the comparison. On a busy atlas page or a discrete GPU, a batched transfer into a fresh page may finish sooner. Client DMA-BUF imports continue to use the external-memory path. [VK_EXT_host_image_copy](https://docs.vulkan.org/refpages/latest/refpages/source/VK_EXT_host_image_copy.html)

### Dynamic rendering local read

Query `dynamicRenderingLocalRead`. Start with a single-sample color attachment, explicit attachment mappings, and a by-region dependency between the producer and the local read. Use a scene with a real same-pixel operation that otherwise needs an intermediate. Ordinary source-over blending already has a fixed-function path. Gaussian blur and Liquid Glass refraction read neighboring or displaced pixels, so keep their sampled backdrop and downsampled blur cache. Validate overlap, rounded edges, and partial damage against the baseline. [VK_KHR_dynamic_rendering_local_read](https://docs.vulkan.org/refpages/latest/refpages/source/VK_KHR_dynamic_rendering_local_read.html)

### Push descriptors

Check core `pushDescriptor` support or enable the Vulkan 1.3 extension route. Size the push-descriptor layout within `maxPushDescriptors`. Start with one short-lived effect pass and measure command recording separately from GPU execution. Persistent glyph and icon atlases can continue using cached sets. The draw count and blur sample count are the same in this experiment. [VK_KHR_push_descriptor](https://docs.vulkan.org/refpages/latest/refpages/source/VK_KHR_push_descriptor.html)

## How to decide what ships

Start with host image copy on integrated and discrete GPUs. Test local reads on a tile-based GPU with bandwidth counters. Prioritize push descriptors when profiles show measurable CPU time spent updating or binding descriptors.

For each experiment, alternate enabled and disabled runs on the same driver, resolution, scale, and refresh rate. Keep cold and warm results separate. Compare output pixels, missed presentations, and p99 frame time. Also report bytes staged and upload latency for host copies, external memory traffic for local reads where counters exist, and render-thread recording time for push descriptors. Enable a path by default where it produces a repeatable gain and passes the [renderer validation gates](VULKAN-ROADMAP.md#validation-and-promotion-gates). VRR, direct scanout, and overlay eligibility still follow the capabilities of the output and DRM planes.
