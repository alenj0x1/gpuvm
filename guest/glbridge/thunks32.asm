.686
.model flat
EXTERN _bridge_resolve@4:PROC
EXTERN _g_fn:DWORD
.code
DrvCopyContext PROC
 mov eax, dword ptr [_g_fn + 0]
 test eax, eax
 jz slow_0
 jmp eax
slow_0:
 push ecx
 push edx
 push 0
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvCopyContext ENDP
DrvCreateContext PROC
 mov eax, dword ptr [_g_fn + 4]
 test eax, eax
 jz slow_1
 jmp eax
slow_1:
 push ecx
 push edx
 push 1
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvCreateContext ENDP
DrvCreateLayerContext PROC
 mov eax, dword ptr [_g_fn + 8]
 test eax, eax
 jz slow_2
 jmp eax
slow_2:
 push ecx
 push edx
 push 2
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvCreateLayerContext ENDP
DrvDeleteContext PROC
 mov eax, dword ptr [_g_fn + 12]
 test eax, eax
 jz slow_3
 jmp eax
slow_3:
 push ecx
 push edx
 push 3
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvDeleteContext ENDP
DrvDescribeLayerPlane PROC
 mov eax, dword ptr [_g_fn + 16]
 test eax, eax
 jz slow_4
 jmp eax
slow_4:
 push ecx
 push edx
 push 4
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvDescribeLayerPlane ENDP
DrvDescribePixelFormat PROC
 mov eax, dword ptr [_g_fn + 20]
 test eax, eax
 jz slow_5
 jmp eax
slow_5:
 push ecx
 push edx
 push 5
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvDescribePixelFormat ENDP
DrvGetLayerPaletteEntries PROC
 mov eax, dword ptr [_g_fn + 24]
 test eax, eax
 jz slow_6
 jmp eax
slow_6:
 push ecx
 push edx
 push 6
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvGetLayerPaletteEntries ENDP
DrvGetProcAddress PROC
 mov eax, dword ptr [_g_fn + 28]
 test eax, eax
 jz slow_7
 jmp eax
slow_7:
 push ecx
 push edx
 push 7
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvGetProcAddress ENDP
DrvPresentBuffers PROC
 mov eax, dword ptr [_g_fn + 32]
 test eax, eax
 jz slow_8
 jmp eax
slow_8:
 push ecx
 push edx
 push 8
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvPresentBuffers ENDP
DrvRealizeLayerPalette PROC
 mov eax, dword ptr [_g_fn + 36]
 test eax, eax
 jz slow_9
 jmp eax
slow_9:
 push ecx
 push edx
 push 9
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvRealizeLayerPalette ENDP
DrvReleaseContext PROC
 mov eax, dword ptr [_g_fn + 40]
 test eax, eax
 jz slow_10
 jmp eax
slow_10:
 push ecx
 push edx
 push 10
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvReleaseContext ENDP
DrvSetCallbackProcs PROC
 mov eax, dword ptr [_g_fn + 44]
 test eax, eax
 jz slow_11
 jmp eax
slow_11:
 push ecx
 push edx
 push 11
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvSetCallbackProcs ENDP
DrvSetContext PROC
 mov eax, dword ptr [_g_fn + 48]
 test eax, eax
 jz slow_12
 jmp eax
slow_12:
 push ecx
 push edx
 push 12
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvSetContext ENDP
DrvSetLayerPaletteEntries PROC
 mov eax, dword ptr [_g_fn + 52]
 test eax, eax
 jz slow_13
 jmp eax
slow_13:
 push ecx
 push edx
 push 13
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvSetLayerPaletteEntries ENDP
DrvSetPixelFormat PROC
 mov eax, dword ptr [_g_fn + 56]
 test eax, eax
 jz slow_14
 jmp eax
slow_14:
 push ecx
 push edx
 push 14
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvSetPixelFormat ENDP
DrvShareLists PROC
 mov eax, dword ptr [_g_fn + 60]
 test eax, eax
 jz slow_15
 jmp eax
slow_15:
 push ecx
 push edx
 push 15
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvShareLists ENDP
DrvSwapBuffers PROC
 mov eax, dword ptr [_g_fn + 64]
 test eax, eax
 jz slow_16
 jmp eax
slow_16:
 push ecx
 push edx
 push 16
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvSwapBuffers ENDP
DrvSwapLayerBuffers PROC
 mov eax, dword ptr [_g_fn + 68]
 test eax, eax
 jz slow_17
 jmp eax
slow_17:
 push ecx
 push edx
 push 17
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvSwapLayerBuffers ENDP
DrvValidateVersion PROC
 mov eax, dword ptr [_g_fn + 72]
 test eax, eax
 jz slow_18
 jmp eax
slow_18:
 push ecx
 push edx
 push 18
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
DrvValidateVersion ENDP
vkCreateInstance PROC
 mov eax, dword ptr [_g_fn + 76]
 test eax, eax
 jz slow_19
 jmp eax
slow_19:
 push ecx
 push edx
 push 19
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vkCreateInstance ENDP
vkEnumerateInstanceExtensionProperties PROC
 mov eax, dword ptr [_g_fn + 80]
 test eax, eax
 jz slow_20
 jmp eax
slow_20:
 push ecx
 push edx
 push 20
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vkEnumerateInstanceExtensionProperties ENDP
vkEnumerateInstanceLayerProperties PROC
 mov eax, dword ptr [_g_fn + 84]
 test eax, eax
 jz slow_21
 jmp eax
slow_21:
 push ecx
 push edx
 push 21
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vkEnumerateInstanceLayerProperties ENDP
vkEnumerateInstanceVersion PROC
 mov eax, dword ptr [_g_fn + 88]
 test eax, eax
 jz slow_22
 jmp eax
slow_22:
 push ecx
 push edx
 push 22
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vkEnumerateInstanceVersion ENDP
vkGetInstanceProcAddr PROC
 mov eax, dword ptr [_g_fn + 92]
 test eax, eax
 jz slow_23
 jmp eax
slow_23:
 push ecx
 push edx
 push 23
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vkGetInstanceProcAddr ENDP
vkGetProcAddressNV PROC
 mov eax, dword ptr [_g_fn + 96]
 test eax, eax
 jz slow_24
 jmp eax
slow_24:
 push ecx
 push edx
 push 24
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vkGetProcAddressNV ENDP
vk_gr2608GetDeviceProcAddr PROC
 mov eax, dword ptr [_g_fn + 100]
 test eax, eax
 jz slow_25
 jmp eax
slow_25:
 push ecx
 push edx
 push 25
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vk_gr2608GetDeviceProcAddr ENDP
vk_gr2608GetInstanceProcAddr PROC
 mov eax, dword ptr [_g_fn + 104]
 test eax, eax
 jz slow_26
 jmp eax
slow_26:
 push ecx
 push edx
 push 26
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vk_gr2608GetInstanceProcAddr ENDP
vk_icdEnumerateAdapterPhysicalDevices PROC
 mov eax, dword ptr [_g_fn + 108]
 test eax, eax
 jz slow_27
 jmp eax
slow_27:
 push ecx
 push edx
 push 27
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vk_icdEnumerateAdapterPhysicalDevices ENDP
vk_icdGetInstanceProcAddr PROC
 mov eax, dword ptr [_g_fn + 112]
 test eax, eax
 jz slow_28
 jmp eax
slow_28:
 push ecx
 push edx
 push 28
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vk_icdGetInstanceProcAddr ENDP
vk_icdGetPhysicalDeviceProcAddr PROC
 mov eax, dword ptr [_g_fn + 116]
 test eax, eax
 jz slow_29
 jmp eax
slow_29:
 push ecx
 push edx
 push 29
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vk_icdGetPhysicalDeviceProcAddr ENDP
vk_icdNegotiateLoaderICDInterfaceVersion PROC
 mov eax, dword ptr [_g_fn + 120]
 test eax, eax
 jz slow_30
 jmp eax
slow_30:
 push ecx
 push edx
 push 30
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vk_icdNegotiateLoaderICDInterfaceVersion ENDP
vk_optimusGetDeviceProcAddr PROC
 mov eax, dword ptr [_g_fn + 124]
 test eax, eax
 jz slow_31
 jmp eax
slow_31:
 push ecx
 push edx
 push 31
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vk_optimusGetDeviceProcAddr ENDP
vk_optimusGetInstanceProcAddr PROC
 mov eax, dword ptr [_g_fn + 128]
 test eax, eax
 jz slow_32
 jmp eax
slow_32:
 push ecx
 push edx
 push 32
 call _bridge_resolve@4
 pop edx
 pop ecx
 jmp eax
vk_optimusGetInstanceProcAddr ENDP
END
