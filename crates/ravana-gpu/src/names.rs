//! Names of the console's graphics methods by table slot, for logs. Slots
//! are the console's: the PC interface order, with the console's own
//! methods where the console puts them.

use crate::object::kind;

/// The methods every object shares.
const COMMON: [&str; 8] = [
    "QueryInterface",
    "AddRef",
    "Release",
    "GetPrivateData",
    "SetPrivateData",
    "SetPrivateDataInterface",
    "SetName",
    "GetDevice",
];

/// The console texture layout library's texture computer, which has no
/// interface query and none of the common methods.
const TEXTURE_COMPUTER: [&str; 14] = [
    "AddRef",
    "Release",
    "GetResourceLayout",
    "GetResourceSizeBytes",
    "GetResourceBaseAlignmentBytes",
    "GetMipLevelOffsetBytes",
    "GetTexelElementOffsetBytes",
    "GetTexelCoordinate",
    "CopyIntoSubresource",
    "CopyFromSubresource",
    "GetResourceTiling",
    "GetTextureViewDescriptor",
    "IsTiledResource",
    "GetSwizzlePatternInfo",
];

/// The device's methods past the common ones that Ravana knows by slot.
const DEVICE: &[(usize, &str)] = &[
    (7, "GetNodeCount"),
    (8, "CreateCommandQueue"),
    (9, "CreateCommandAllocator"),
    (10, "CreateGraphicsPipelineState"),
    (11, "CreateComputePipelineState"),
    (12, "CreateCommandList"),
    (13, "CheckFeatureSupport"),
    (14, "CreateDescriptorHeap"),
    (15, "GetDescriptorHandleIncrementSize"),
    (16, "CreateRootSignature"),
    (17, "CreateConstantBufferView"),
    (18, "CreateShaderResourceView"),
    (19, "CreateUnorderedAccessView"),
    (20, "CreateRenderTargetView"),
    (21, "CreateDepthStencilView"),
    (22, "CreateSampler"),
    (23, "CopyDescriptors"),
    (24, "CopyDescriptorsSimple"),
    (25, "GetResourceAllocationInfo"),
    (26, "GetCustomHeapProperties"),
    (27, "CreateCommittedResource"),
    (28, "CreateHeap"),
    (29, "CreatePlacedResource"),
    (30, "CreateReservedResource"),
    (31, "CreateSharedHandle"),
    (32, "OpenSharedHandle"),
    (33, "OpenSharedHandleByName"),
    (34, "MakeResident"),
    (35, "Evict"),
    (36, "CreateFence"),
    (37, "GetDeviceRemovedReason"),
    (38, "GetCopyableFootprints"),
    (39, "CreateQueryHeap"),
    (40, "SetStablePowerState"),
    (41, "CreateCommandSignature"),
    (42, "GetResourceTiling"),
    (43, "GetAdapterLuid"),
    (48, "CreateCommandQueueX"),
    (57, "DeserializeGraphicsPipelineStateX"),
    (61, "CreateSamplerX"),
    (62, "CreateComputePipelineStateX"),
    (67, "DeserializeComputePipelineStateX"),
    (69, "SetDebugErrorFilterX"),
    (70, "CreatePlacedRawShaderResourceViewX"),
    (71, "CreatePlacedRawUnorderedAccessViewX"),
    (73, "CreateCommandListX"),
    (74, "RegisterPagePoolX"),
    (75, "UnregisterPagePoolX"),
    (76, "CreateCommittedResourceX"),
    (78, "SetFrameIntervalX"),
    (79, "ScheduleFrameEventX"),
    (80, "WaitFrameEventX"),
    (81, "GetFrameStatisticsX"),
    (86, "CreatePipelineState"),
    (108, "GetResourceAllocationInfo2"),
    (127, "CreateCommittedResource3"),
    (133, "CreatePlacedResourceX1"),
];

/// The command queue's known methods.
const QUEUE: &[(usize, &str)] = &[
    (8, "UpdateTileMappings"),
    (9, "CopyTileMappings"),
    (10, "ExecuteCommandLists"),
    (16, "Signal"),
    (17, "Wait"),
    (18, "GetTimestampFrequency"),
    (28, "GetDesc"),
    (31, "CopyPageMappingsBatchX"),
    (32, "PresentX"),
    (35, "ExecuteCommandLists2X"),
    (36, "EnableLiveDebuggingX"),
    (37, "WaitX"),
];

/// The command list's known methods.
const LIST: &[(usize, &str)] = &[
    (8, "GetType"),
    (9, "Close"),
    (10, "Reset"),
    (11, "ClearState"),
    (12, "DrawInstanced"),
    (13, "DrawIndexedInstanced"),
    (14, "Dispatch"),
    (15, "CopyBufferRegion"),
    (16, "CopyTextureRegion"),
    (17, "CopyResource"),
    (18, "CopyTiles"),
    (19, "ResolveSubresource"),
    (20, "IASetPrimitiveTopology"),
    (21, "RSSetViewports"),
    (22, "RSSetScissorRects"),
    (23, "OMSetBlendFactor"),
    (24, "OMSetStencilRef"),
    (25, "SetPipelineState"),
    (26, "ResourceBarrier"),
    (27, "ExecuteBundle"),
    (28, "BeginQuery"),
    (29, "EndQuery"),
    (30, "ResolveQueryData"),
    (31, "SetPredication"),
    (32, "SetDescriptorHeaps"),
    (33, "SetComputeRootSignature"),
    (34, "SetGraphicsRootSignature"),
    (35, "SetComputeRootDescriptorTable"),
    (36, "SetGraphicsRootDescriptorTable"),
    (37, "SetComputeRoot32BitConstant"),
    (38, "SetGraphicsRoot32BitConstant"),
    (39, "SetComputeRoot32BitConstants"),
    (40, "SetGraphicsRoot32BitConstants"),
    (41, "SetComputeRootConstantBufferView"),
    (42, "SetGraphicsRootConstantBufferView"),
    (43, "SetComputeRootShaderResourceView"),
    (44, "SetGraphicsRootShaderResourceView"),
    (45, "SetComputeRootUnorderedAccessView"),
    (46, "SetGraphicsRootUnorderedAccessView"),
    (47, "IASetIndexBuffer"),
    (48, "IASetVertexBuffers"),
    (50, "OMSetRenderTargets"),
    (51, "ClearDepthStencilView"),
    (52, "ClearRenderTargetView"),
    (53, "ClearUnorderedAccessViewUint"),
    (54, "ClearUnorderedAccessViewFloat"),
    (61, "ExecuteIndirect"),
    (62, "CopyMemoryToMemoryX"),
    (70, "OMSetDepthBoundsX"),
    (71, "Write32BitValueBottomOfPipeX"),
    (72, "Write64BitValueBottomOfPipeX"),
    (73, "Wait32BitValueX"),
    (74, "Wait64BitValueX"),
    (75, "SetPixelShaderDepthForceZOrderX"),
    (80, "DispatchX"),
    (85, "CopyTextureRegionX"),
    (86, "CopyResourceX"),
    (100, "DispatchMeshX"),
    (101, "DriverHintX"),
    (126, "RSSetShadingRate"),
    (128, "RSSetShadingRateX"),
    (129, "DispatchMesh"),
    (131, "SyncTopOfPipeX"),
    (132, "SyncBottomOfPipeX"),
    (139, "ResetX"),
    (142, "OMSetSampleMaskX"),
    (146, "Barrier"),
    (148, "AllocateFromCommandAllocatorX"),
];

/// The fence's methods.
const FENCE: &[(usize, &str)] = &[
    (8, "GetCompletedValue"),
    (9, "SetEventOnCompletion"),
    (10, "Signal"),
    (11, "GetCreationFlags"),
    (12, "GetGpuAddressX"),
];

/// The resource's methods.
const RESOURCE: &[(usize, &str)] = &[
    (8, "Map"),
    (9, "Unmap"),
    (10, "GetDesc"),
    (11, "GetGPUVirtualAddress"),
    (12, "WriteToSubresource"),
    (13, "ReadFromSubresource"),
    (14, "GetHeapProperties"),
    (15, "GetProtectedResourceSession"),
    (16, "GetDesc1"),
];

/// The descriptor heap's methods.
const DESCRIPTOR_HEAP: &[(usize, &str)] = &[
    (8, "GetDesc"),
    (9, "GetCPUDescriptorHandleForHeapStart"),
    (10, "GetGPUDescriptorHandleForHeapStart"),
];

/// The command allocator's methods.
const ALLOCATOR: &[(usize, &str)] = &[(8, "Reset")];

/// The name of method `slot` of an object of `kind`, or `"?"`.
pub(crate) fn method(object: u8, slot: usize) -> &'static str {
    if object == kind::TEXTURE_COMPUTER {
        return TEXTURE_COMPUTER.get(slot).copied().unwrap_or("?");
    }
    if let Some(&name) = COMMON
        .get(slot)
        .filter(|_| !(object == kind::DEVICE && slot == 7))
    {
        return name;
    }
    let names: &[(usize, &str)] = match object {
        kind::DEVICE => DEVICE,
        kind::QUEUE => QUEUE,
        kind::LIST => LIST,
        kind::FENCE => FENCE,
        kind::RESOURCE => RESOURCE,
        kind::DESCRIPTOR_HEAP => DESCRIPTOR_HEAP,
        kind::ALLOCATOR => ALLOCATOR,
        _ => &[],
    };
    names
        .iter()
        .find(|&&(at, _)| at == slot)
        .map_or("?", |&(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::method;
    use crate::object::kind;

    /// Names come from the shared slots first, then the kind's own.
    #[test]
    fn names() {
        assert_eq!(method(kind::QUEUE, 0), "QueryInterface");
        assert_eq!(method(kind::DEVICE, 7), "GetNodeCount");
        assert_eq!(method(kind::DEVICE, 133), "CreatePlacedResourceX1");
        assert_eq!(method(kind::LIST, 999), "?");
        assert_eq!(method(kind::TEXTURE_COMPUTER, 0), "AddRef");
        assert_eq!(
            method(kind::TEXTURE_COMPUTER, 11),
            "GetTextureViewDescriptor"
        );
    }
}
