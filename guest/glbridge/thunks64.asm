EXTERN bridge_resolve:PROC
EXTERN g_fn:QWORD
.code
resolve_common PROC
 push rcx
 push rdx
 push r8
 push r9
 sub rsp, 68h
 movdqu [rsp+20h], xmm0
 movdqu [rsp+30h], xmm1
 movdqu [rsp+40h], xmm2
 movdqu [rsp+50h], xmm3
 mov ecx, eax
 call bridge_resolve
 movdqu xmm0, [rsp+20h]
 movdqu xmm1, [rsp+30h]
 movdqu xmm2, [rsp+40h]
 movdqu xmm3, [rsp+50h]
 add rsp, 68h
 pop r9
 pop r8
 pop rdx
 pop rcx
 jmp rax
resolve_common ENDP
DrvCopyContext PROC
 mov rax, qword ptr [g_fn + 0]
 test rax, rax
 jz slow_0
 jmp rax
slow_0:
 mov eax, 0
 jmp resolve_common
DrvCopyContext ENDP
DrvCreateContext PROC
 mov rax, qword ptr [g_fn + 8]
 test rax, rax
 jz slow_1
 jmp rax
slow_1:
 mov eax, 1
 jmp resolve_common
DrvCreateContext ENDP
DrvCreateLayerContext PROC
 mov rax, qword ptr [g_fn + 16]
 test rax, rax
 jz slow_2
 jmp rax
slow_2:
 mov eax, 2
 jmp resolve_common
DrvCreateLayerContext ENDP
DrvDeleteContext PROC
 mov rax, qword ptr [g_fn + 24]
 test rax, rax
 jz slow_3
 jmp rax
slow_3:
 mov eax, 3
 jmp resolve_common
DrvDeleteContext ENDP
DrvDescribeLayerPlane PROC
 mov rax, qword ptr [g_fn + 32]
 test rax, rax
 jz slow_4
 jmp rax
slow_4:
 mov eax, 4
 jmp resolve_common
DrvDescribeLayerPlane ENDP
DrvDescribePixelFormat PROC
 mov rax, qword ptr [g_fn + 40]
 test rax, rax
 jz slow_5
 jmp rax
slow_5:
 mov eax, 5
 jmp resolve_common
DrvDescribePixelFormat ENDP
DrvGetLayerPaletteEntries PROC
 mov rax, qword ptr [g_fn + 48]
 test rax, rax
 jz slow_6
 jmp rax
slow_6:
 mov eax, 6
 jmp resolve_common
DrvGetLayerPaletteEntries ENDP
DrvGetProcAddress PROC
 mov rax, qword ptr [g_fn + 56]
 test rax, rax
 jz slow_7
 jmp rax
slow_7:
 mov eax, 7
 jmp resolve_common
DrvGetProcAddress ENDP
DrvPresentBuffers PROC
 mov rax, qword ptr [g_fn + 64]
 test rax, rax
 jz slow_8
 jmp rax
slow_8:
 mov eax, 8
 jmp resolve_common
DrvPresentBuffers ENDP
DrvRealizeLayerPalette PROC
 mov rax, qword ptr [g_fn + 72]
 test rax, rax
 jz slow_9
 jmp rax
slow_9:
 mov eax, 9
 jmp resolve_common
DrvRealizeLayerPalette ENDP
DrvReleaseContext PROC
 mov rax, qword ptr [g_fn + 80]
 test rax, rax
 jz slow_10
 jmp rax
slow_10:
 mov eax, 10
 jmp resolve_common
DrvReleaseContext ENDP
DrvSetCallbackProcs PROC
 mov rax, qword ptr [g_fn + 88]
 test rax, rax
 jz slow_11
 jmp rax
slow_11:
 mov eax, 11
 jmp resolve_common
DrvSetCallbackProcs ENDP
DrvSetContext PROC
 mov rax, qword ptr [g_fn + 96]
 test rax, rax
 jz slow_12
 jmp rax
slow_12:
 mov eax, 12
 jmp resolve_common
DrvSetContext ENDP
DrvSetLayerPaletteEntries PROC
 mov rax, qword ptr [g_fn + 104]
 test rax, rax
 jz slow_13
 jmp rax
slow_13:
 mov eax, 13
 jmp resolve_common
DrvSetLayerPaletteEntries ENDP
DrvSetPixelFormat PROC
 mov rax, qword ptr [g_fn + 112]
 test rax, rax
 jz slow_14
 jmp rax
slow_14:
 mov eax, 14
 jmp resolve_common
DrvSetPixelFormat ENDP
DrvShareLists PROC
 mov rax, qword ptr [g_fn + 120]
 test rax, rax
 jz slow_15
 jmp rax
slow_15:
 mov eax, 15
 jmp resolve_common
DrvShareLists ENDP
DrvSwapBuffers PROC
 mov rax, qword ptr [g_fn + 128]
 test rax, rax
 jz slow_16
 jmp rax
slow_16:
 mov eax, 16
 jmp resolve_common
DrvSwapBuffers ENDP
DrvSwapLayerBuffers PROC
 mov rax, qword ptr [g_fn + 136]
 test rax, rax
 jz slow_17
 jmp rax
slow_17:
 mov eax, 17
 jmp resolve_common
DrvSwapLayerBuffers ENDP
DrvValidateVersion PROC
 mov rax, qword ptr [g_fn + 144]
 test rax, rax
 jz slow_18
 jmp rax
slow_18:
 mov eax, 18
 jmp resolve_common
DrvValidateVersion ENDP
vkCreateInstance PROC
 mov rax, qword ptr [g_fn + 152]
 test rax, rax
 jz slow_19
 jmp rax
slow_19:
 mov eax, 19
 jmp resolve_common
vkCreateInstance ENDP
vkEnumerateInstanceExtensionProperties PROC
 mov rax, qword ptr [g_fn + 160]
 test rax, rax
 jz slow_20
 jmp rax
slow_20:
 mov eax, 20
 jmp resolve_common
vkEnumerateInstanceExtensionProperties ENDP
vkEnumerateInstanceLayerProperties PROC
 mov rax, qword ptr [g_fn + 168]
 test rax, rax
 jz slow_21
 jmp rax
slow_21:
 mov eax, 21
 jmp resolve_common
vkEnumerateInstanceLayerProperties ENDP
vkEnumerateInstanceVersion PROC
 mov rax, qword ptr [g_fn + 176]
 test rax, rax
 jz slow_22
 jmp rax
slow_22:
 mov eax, 22
 jmp resolve_common
vkEnumerateInstanceVersion ENDP
vkGetInstanceProcAddr PROC
 mov rax, qword ptr [g_fn + 184]
 test rax, rax
 jz slow_23
 jmp rax
slow_23:
 mov eax, 23
 jmp resolve_common
vkGetInstanceProcAddr ENDP
vkGetProcAddressNV PROC
 mov rax, qword ptr [g_fn + 192]
 test rax, rax
 jz slow_24
 jmp rax
slow_24:
 mov eax, 24
 jmp resolve_common
vkGetProcAddressNV ENDP
vk_gr2608GetDeviceProcAddr PROC
 mov rax, qword ptr [g_fn + 200]
 test rax, rax
 jz slow_25
 jmp rax
slow_25:
 mov eax, 25
 jmp resolve_common
vk_gr2608GetDeviceProcAddr ENDP
vk_gr2608GetInstanceProcAddr PROC
 mov rax, qword ptr [g_fn + 208]
 test rax, rax
 jz slow_26
 jmp rax
slow_26:
 mov eax, 26
 jmp resolve_common
vk_gr2608GetInstanceProcAddr ENDP
vk_icdEnumerateAdapterPhysicalDevices PROC
 mov rax, qword ptr [g_fn + 216]
 test rax, rax
 jz slow_27
 jmp rax
slow_27:
 mov eax, 27
 jmp resolve_common
vk_icdEnumerateAdapterPhysicalDevices ENDP
vk_icdGetInstanceProcAddr PROC
 mov rax, qword ptr [g_fn + 224]
 test rax, rax
 jz slow_28
 jmp rax
slow_28:
 mov eax, 28
 jmp resolve_common
vk_icdGetInstanceProcAddr ENDP
vk_icdGetPhysicalDeviceProcAddr PROC
 mov rax, qword ptr [g_fn + 232]
 test rax, rax
 jz slow_29
 jmp rax
slow_29:
 mov eax, 29
 jmp resolve_common
vk_icdGetPhysicalDeviceProcAddr ENDP
vk_icdNegotiateLoaderICDInterfaceVersion PROC
 mov rax, qword ptr [g_fn + 240]
 test rax, rax
 jz slow_30
 jmp rax
slow_30:
 mov eax, 30
 jmp resolve_common
vk_icdNegotiateLoaderICDInterfaceVersion ENDP
vk_optimusGetDeviceProcAddr PROC
 mov rax, qword ptr [g_fn + 248]
 test rax, rax
 jz slow_31
 jmp rax
slow_31:
 mov eax, 31
 jmp resolve_common
vk_optimusGetDeviceProcAddr ENDP
vk_optimusGetInstanceProcAddr PROC
 mov rax, qword ptr [g_fn + 256]
 test rax, rax
 jz slow_32
 jmp rax
slow_32:
 mov eax, 32
 jmp resolve_common
vk_optimusGetInstanceProcAddr ENDP
END
