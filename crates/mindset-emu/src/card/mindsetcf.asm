; Master boot record and boot sector of the blank cards from mindsetcf.pl
;
; The boot sector only says that there is no DOS yet. SYS.COM of MS-DOS for
; Mindset replaces it with the one of the floppy, and that one starts from
; drive A. So the master boot record corrects the drive and the geometry in
; memory each time. It asks INT 13h for the geometry: any card will do.
;
;	nasm -f bin -DMBR -o mbr.bin mindsetcf.asm
;	nasm -f bin -o boot.bin mindsetcf.asm
;
; mindsetcf.pl has the two files as hexadecimal numbers at its end.

;
; XTIDE Universal BIOS and Associated Tools
; Copyright (C) 2009-2010 by Tomi Tilli, 2011-2026 by XTIDE Universal BIOS Team.
;
; This program is free software; you can redistribute it and/or modify
; it under the terms of the GNU General Public License as published by
; the Free Software Foundation; either version 2 of the License, or
; (at your option) any later version.
;
; This program is distributed in the hope that it will be useful,
; but WITHOUT ANY WARRANTY; without even the implied warranty of
; MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
; GNU General Public License for more details.
; Visit http://www.gnu.org/licenses/old-licenses/gpl-2.0.html
;

	CPU	186
	BITS	16

BOOT	equ	7C00h

;--------------------------------------------------------------------
; Shows the message at CS:SI, and starts again when a key is pressed
;--------------------------------------------------------------------
%macro SHOW_MESSAGE 0
ShowMessage:
	cs lodsb
	test	al, al
	jz	.WaitForKey
	mov	ah, 0Eh
	mov	bx, 7
	int	10h
	jmp	ShowMessage
.WaitForKey:
	xor	ah, ah
	int	16h
	int	19h
%endmacro


%ifdef MBR
;--------------------------------------------------------------------
; Master boot record: starts the active partition
;	Parameters:	DL:	Drive number
;--------------------------------------------------------------------
RELOCATED	equ	0600h

	ORG	RELOCATED

	cli
	xor	ax, ax
	mov	ss, ax
	mov	sp, BOOT
	mov	ds, ax
	mov	es, ax
	sti
	cld
	mov	si, BOOT
	mov	di, RELOCATED
	mov	cx, 256
	rep	movsw
	jmp	0:.Relocated
.Relocated:

	push	dx
	mov	ah, 8			; Geometry
	int	13h
	mov	bp, dx			; Last head to high byte
	pop	dx
	mov	si, szReadError
	jc	ShowMessage
	push	ds
	pop	es
	and	cx, 3Fh
	mov	di, cx			; DI = sectors per track
	shr	bp, 8
	inc	bp			; BP = heads

	mov	si, PartitionTable
	mov	cx, 4
.NextEntry:
	cmp	byte [si], 80h
	je	.Found
	add	si, 16
	loop	.NextEntry
.NotFound:
	mov	si, szNoPartition
	jmp	ShowMessage

.Found:
	push	dx
	mov	ax, [si+8]		; First sector of the partition
	mov	dx, [si+10]
	div	di			; AX = track, DX = sector - 1
	mov	cx, dx
	inc	cx
	xor	dx, dx
	div	bp			; AX = cylinder, DX = head
	mov	ch, al
	shl	ah, 6
	or	cl, ah
	mov	ax, dx
	pop	dx
	mov	dh, al
	mov	bx, BOOT
	mov	ax, 0201h
	int	13h
	mov	si, szReadError
	jc	ShowMessage
	cmp	word [BOOT+510], 0AA55h
	jne	.NotFound

	; The boot sector of Mindset has the drive at 1Eh. Others don't.
	cmp	word [BOOT+3], "MI"
	jne	.Start
	cmp	word [BOOT+5], "ND"
	jne	.Start
	mov	[BOOT+18h], di
	mov	[BOOT+1Ah], bp
	mov	[BOOT+1Eh], dl
.Start:
	jmp	0:BOOT

	SHOW_MESSAGE

szReadError:	db	13, 10, "Card read error. Press a key.", 0
szNoPartition:	db	13, 10, "No partition to start from."
		db	13, 10, "Press a key.", 0

	times	1BEh-($-$$)	db	0
PartitionTable:
	times	64	db	0
	dw	0AA55h

%else
;--------------------------------------------------------------------
; Boot sector of the blank partition. mindsetcf.pl fills in the numbers.
;--------------------------------------------------------------------
	ORG	BOOT

	jmp	strict near Start	; IO.SYS ignores the numbers without E9h here
	db	"MINDSET "
	dw	512			; Bytes per sector
	times	17	db	0	; From sectors per cluster to hidden sectors
	db	0			; Drive

Start:
	cld
	mov	si, szNoSystem
	SHOW_MESSAGE

szNoSystem:
	db	13, 10, "No DOS on this card yet. Start DOS from"
	db	13, 10, "a floppy, go to A: and type"
	db	13, 10, "  SYS C:"
	db	13, 10, "  COPY COMMAND.COM C:"
	db	13, 10, "Press a key.", 0

	times	510-($-$$)	db	0
	dw	0AA55h
%endif
