.bits native
.ram 8K
; Built-in calculator for numbers of any size, split into chunks.
; It works at the CPU's own width ("native"), and needs one more constant:
;   limbs = chunks per operand, each `bits` wide
; Chunks are stored least significant first, and carries travel from one to
; the next through the C flag. Loops count down with `sub` + `cbnz`, which
; leave the flags alone.
;
; Input ports : A in 0..limbs-1, B in limbs..2*limbs-1, then 2*limbs = low bit
;               of the operation, 2*limbs+1 = high bit (0 + 1 - 2 * 3 /)
; Output      : one flag (negative, or divide by zero), then 2*limbs chunks
; Memory      : A at 0, B at limbs, result P at 2*limbs, spare word at 4*limbs
; Registers   : r0 = 0, r5 = flag, a0 = chunk, a1 = chunk count, a2 = bit count

start:
    mov  a0, #0
copy:                           ; ports -> memory
    in   r1, a0
    str  r1, [a0]
    add  a0, a0, #1
    cmp  a0, #limbs*2
    bne  copy
    in   r1, #limbs*2           ; operation, low bit
    in   r2, #limbs*2+1         ; operation, high bit
    cbnz r2, mul_or_div
    cbnz r1, subtract

add_:                           ; P = A + B
    mov  a0, #0
    mov  a1, #limbs
    adds r0, r0, #0             ; clear the carry
add_loop:
    ldr  r1, [a0]
    ldr  r2, [a0, #limbs]
    adcs r1, r1, r2
    str  r1, [a0, #limbs*2]
    add  a0, a0, #1
    sub  a1, a1, #1
    cbnz a1, add_loop
    adc  r1, r0, r0             ; the carry out becomes one more chunk
    str  r1, [a0, #limbs*2]
    b    emit

subtract:                       ; P = A - B, negated if it went below zero
    mov  a0, #0
    mov  a1, #limbs
    cmp  r0, r0                 ; C = 1: no borrow
sub_loop:
    ldr  r1, [a0]
    ldr  r2, [a0, #limbs]
    sbcs r1, r1, r2
    str  r1, [a0, #limbs*2]
    add  a0, a0, #1
    sub  a1, a1, #1
    cbnz a1, sub_loop
    bhs  emit                   ; no borrow: already right
    mov  r5, #1
    mov  a0, #0
    mov  a1, #limbs
    cmp  r0, r0
neg_loop:                       ; P = 0 - P
    ldr  r1, [a0, #limbs*2]
    sbcs r1, r0, r1
    str  r1, [a0, #limbs*2]
    add  a0, a0, #1
    sub  a1, a1, #1
    cbnz a1, neg_loop
    b    emit

mul_or_div:
    cbnz r1, divide

multiply:                       ; P = A * B by shift and add
    mov  a2, #limbs*bits
mul_bit:
    mov  a0, #0                 ; P = P * 2
    mov  a1, #limbs*2
    adds r0, r0, #0
mul_shift_p:
    ldr  r1, [a0, #limbs*2]
    adcs r1, r1, r1
    str  r1, [a0, #limbs*2]
    add  a0, a0, #1
    sub  a1, a1, #1
    cbnz a1, mul_shift_p
    mov  a0, #0                 ; B = B * 2, top bit falls into C
    mov  a1, #limbs
    adds r0, r0, #0
mul_shift_b:
    ldr  r1, [a0, #limbs]
    adcs r1, r1, r1
    str  r1, [a0, #limbs]
    add  a0, a0, #1
    sub  a1, a1, #1
    cbnz a1, mul_shift_b
    blo  mul_next               ; that multiplier bit was 0
    mov  a0, #0                 ; P = P + A
    mov  a1, #limbs
    adds r0, r0, #0
mul_add:
    ldr  r1, [a0, #limbs*2]
    ldr  r2, [a0]
    adcs r1, r1, r2
    str  r1, [a0, #limbs*2]
    add  a0, a0, #1
    sub  a1, a1, #1
    cbnz a1, mul_add
    mov  a1, #limbs             ; push the carry through the upper chunks
mul_carry:
    ldr  r1, [a0, #limbs*2]
    adcs r1, r1, r0
    str  r1, [a0, #limbs*2]
    add  a0, a0, #1
    sub  a1, a1, #1
    cbnz a1, mul_carry
mul_next:
    sub  a2, a2, #1
    cbnz a2, mul_bit
    b    emit

divide:                         ; long division: P = (remainder : quotient)
    mov  a0, #0
    mov  r2, #0
check:                          ; is B zero?
    ldr  r1, [a0, #limbs]
    orr  r2, r2, r1
    add  a0, a0, #1
    cmp  a0, #limbs
    bne  check
    cbnz r2, div_start
    mov  r5, #1
    b    emit
div_start:                      ; the quotient starts as the dividend
    mov  a0, #0
div_copy:
    ldr  r1, [a0]
    str  r1, [a0, #limbs*2]
    add  a0, a0, #1
    cmp  a0, #limbs
    bne  div_copy
    mov  a2, #limbs*bits
div_bit:                        ; shift (remainder : quotient) left one bit
    mov  a0, #0
    mov  a1, #limbs*2
    adds r0, r0, #0
div_shift:
    ldr  r1, [a0, #limbs*2]
    adcs r1, r1, r1
    str  r1, [a0, #limbs*2]
    add  a0, a0, #1
    sub  a1, a1, #1
    cbnz a1, div_shift
    adc  r1, r0, r0             ; bit shifted out of the remainder
    mov  a0, #0
    str  r1, [a0, #limbs*4]
    mov  a1, #limbs
    cmp  r0, r0
div_sub:                        ; try remainder = remainder - B
    ldr  r1, [a0, #limbs*3]
    ldr  r2, [a0, #limbs]
    sbcs r1, r1, r2
    str  r1, [a0, #limbs*3]
    add  a0, a0, #1
    sub  a1, a1, #1
    cbnz a1, div_sub
    bhs  div_keep               ; it fitted
    mov  a0, #0
    ldr  r1, [a0, #limbs*4]     ; borrowed, but fine if a bit overflowed out
    cbnz r1, div_keep
    mov  a1, #limbs             ; did not fit: put B back
    adds r0, r0, #0
div_restore:
    ldr  r1, [a0, #limbs*3]
    ldr  r2, [a0, #limbs]
    adcs r1, r1, r2
    str  r1, [a0, #limbs*3]
    add  a0, a0, #1
    sub  a1, a1, #1
    cbnz a1, div_restore
    b    div_next
div_keep:                       ; this quotient bit is 1
    mov  a0, #0
    ldr  r1, [a0, #limbs*2]
    orr  r1, r1, #1
    str  r1, [a0, #limbs*2]
div_next:
    sub  a2, a2, #1
    cbnz a2, div_bit

emit:
    putn r5
    mov  a0, #0
emit_loop:
    ldr  r1, [a0, #limbs*2]
    putn r1
    add  a0, a0, #1
    cmp  a0, #limbs*2
    bne  emit_loop
    hlt