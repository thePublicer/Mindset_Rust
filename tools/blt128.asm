; BLT128: Mindset GCP throughput test, modelled on tschak909's real-hardware
; video "MINDSET Computer Demo: BLITTER speed." (youtube.com/watch?v=d6G7HrCC3cI):
; 128 opaque 16x16 16-colour ghosts at random positions in one BIOS BLT COPY
; call (INT EFh AH=08h), repeated. Runs for 182 BIOS ticks (10 s) and prints
; the number of passes. See docs/ACCURACY.md "Blitter speed vs real hardware".
;
; Build: yasm -f bin -o BLT.COM tools/blt128.asm
; Run:   put BLT.COM on a raw-image copy of dos.imd (mtools) with
;        AUTOEXEC.BAT = "blt", then e.g. --headless --frames 1600 --screenshot.
org 100h
start:
  mov ax,0002h
  int 0EFh
  push cs
  pop es
  mov ax,0A00h          ; SET PALETTE, border 0
  mov cx,3
  xor dx,dx
  mov bx,pal
  int 0EFh
  mov ah,02h
  mov bx,0000h          ; BH=0 opaque, BL=0 replace
  int 0EFh
  mov cx,128
  mov si,params
fill:
  mov [si+2],cs
  add si,20
  loop fill
  call ticks
  mov bp,dx
sync:
  call ticks
  cmp dx,bp
  je sync
  mov [t0],dx
  mov word [passes],0
again:
  mov cx,128
  mov si,params
rnd:
  call rand
  mov bx,200
  mul bx
  mov [si+10],dx        ; x = rand * 200 / 65536
  call rand
  mov bx,110
  mul bx
  mov [si+12],dx        ; y = rand * 110 / 65536
  add si,20
  loop rnd
  mov ax,0800h
  mov cx,128
  xor dx,dx
  xor si,si
  xor di,di
  push cs
  pop es
  mov bx,params
  int 0EFh
  inc word [passes]
  call ticks
  mov ax,dx
  sub ax,[t0]
  cmp ax,182
  jb again
  mov ax,0003h
  int 10h
  mov ax,[passes]
  call printdec
  mov dl,13
  mov ah,2
  int 21h
  mov dl,10
  mov ah,2
  int 21h
  mov ax,4C00h
  int 21h
rand:                   ; 16-bit LCG, like a C rand()
  mov ax,[seed]
  mov dx,25173
  mul dx
  add ax,13849
  mov [seed],ax
  ret
seed: dw 1234
pal: dw 0000h, 01FFh, 0137h
ticks:
  push cx
  xor ax,ax
  int 1Ah
  pop cx
  ret
printdec:
  xor cx,cx
  mov bx,10
pd1:
  xor dx,dx
  div bx
  push dx
  inc cx
  test ax,ax
  jnz pd1
pd2:
  pop dx
  add dl,'0'
  mov ah,2
  int 21h
  loop pd2
  ret
t0: dw 0
passes: dw 0
ghost:
  db 0,0,2,34,34,32,0,0,0,2,34,34,34,34,32,0,0,34,34,34,34,34,34,0,2,34,17,34,34,17,34,32,2,33,17,18,33,17,18,32,2,33,19,50,33,19,50,32,34,33,19,50,33,19,50,34,34,34,17,34,34,17,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,34,2,34,2,32,34,32,34,32,0,34,0,0,34,0,2
params:
  dw ghost, 0, 8, 0, 0, 199, 56, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 29, 0, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 23, 103, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 149, 4, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 171, 88, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 21, 12, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 196, 45, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 60, 2, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 7, 100, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 4, 44, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 165, 79, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 123, 78, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 118, 19, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 23, 23, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 182, 14, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 3, 64, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 124, 31, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 16, 85, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 138, 59, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 17, 76, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 172, 11, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 131, 74, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 11, 34, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 142, 8, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 165, 38, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 123, 108, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 90, 34, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 63, 83, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 51, 58, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 135, 85, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 4, 65, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 18, 0, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 85, 18, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 181, 60, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 168, 48, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 42, 6, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 19, 75, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 127, 20, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 19, 71, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 55, 18, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 6, 44, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 197, 14, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 135, 18, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 171, 39, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 116, 5, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 106, 35, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 169, 103, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 10, 22, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 69, 19, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 76, 108, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 39, 99, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 118, 5, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 144, 49, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 195, 44, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 126, 43, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 149, 104, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 119, 60, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 11, 100, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 120, 104, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 152, 21, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 112, 93, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 199, 66, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 112, 37, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 70, 15, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 199, 23, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 106, 55, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 196, 15, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 135, 13, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 124, 48, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 168, 32, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 164, 24, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 88, 13, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 179, 89, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 40, 74, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 68, 19, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 184, 41, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 114, 92, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 18, 10, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 101, 27, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 12, 36, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 9, 28, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 129, 106, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 22, 101, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 179, 40, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 78, 58, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 16, 74, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 65, 109, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 18, 88, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 109, 25, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 25, 50, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 49, 90, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 117, 64, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 60, 104, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 92, 109, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 52, 65, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 179, 53, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 44, 74, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 52, 38, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 15, 104, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 90, 68, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 39, 63, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 197, 70, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 120, 42, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 35, 16, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 12, 79, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 42, 18, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 139, 8, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 182, 41, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 43, 0, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 171, 86, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 15, 81, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 22, 97, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 37, 27, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 10, 55, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 100, 94, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 83, 26, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 172, 48, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 71, 68, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 161, 38, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 108, 40, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 175, 73, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 38, 107, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 136, 11, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 195, 33, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 71, 52, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 102, 109, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 144, 35, 16, 16, 0FFFFh
  dw ghost, 0, 8, 0, 0, 134, 14, 16, 16, 0FFFFh
