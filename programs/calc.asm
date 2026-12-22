; Built-in calculator for numbers of any size, split into chunks.
;
; Assembled with two constants:  bits  = width of the CPU's registers
;                                limbs = chunks per operand (each `bits` wide)
; A number is stored as `limbs` chunks, least significant first, exactly the
; way a 64-bit CPU stores a 128-bit integer as two 64-bit halves. Carries and
; borrows travel from chunk to chunk through the carry flag.
;
; Input ports : A chunks 0..limbs-1, B chunks limbs..2*limbs-1,
;               then 2*limbs = low bit of the operation, 2*limbs+1 = high bit
;               (0 add, 1 subtract, 2 multiply, 3 divide)
; Output      : one flag, then 2*limbs result chunks.
;               flag = 1 means negative (subtract) or divide by zero.
;               add: sum (limbs+1 chunks)   sub: |a-b|   mul: product
;               div: quotient chunks, then remainder chunks
;
; Data memory:  A at 0, B at limbs, result P at 2*limbs (2*limbs chunks),
;               one spare word at 4*limbs.  X points at a chunk, Y counts bits.
; Registers:    r0 = 0, r5 = output flag

start:
    ldi r0, 0
    ldx 0
copy:                           ; copy both operands from the ports into memory
    in  r1, [x+0]
    st  [x+0], r1
    addx 1
    cmpx limbs*2
    jnz copy
    in  r1, limbs*2             ; operation, low bit
    in  r2, limbs*2+1           ; operation, high bit
    cmpi r2, 0
    jnz mul_or_div
    cmpi r1, 0
    jnz sub_

add_:                           ; P = A + B
    ldx 0
    cmp r0, r0                  ; clear the carry
add_loop:
    ld  r1, [x+0]
    ld  r2, [x+limbs]
    adc r1, r2
    st  [x+limbs*2], r1
    addx 1                      ; X, Y and cmpx never disturb the carry
    cmpx limbs
    jnz add_loop
    ldi r1, 0
    adc r1, r0                  ; the carry out becomes one more chunk
    st  [x+limbs*2], r1
    jmp emit

sub_:                           ; P = A - B, then negate if it went below zero
    ldx 0
    cmp r0, r0                  ; clear the borrow
sub_loop:
    ld  r1, [x+0]
    ld  r2, [x+limbs]
    sbc r1, r2
    st  [x+limbs*2], r1
    addx 1
    cmpx limbs
    jnz sub_loop
    jnc emit                    ; no borrow: result is already right
    ldi r5, 1
    ldx 0
    cmp r0, r0
neg_loop:                       ; P = 0 - P
    ldi r2, 0
    ld  r1, [x+limbs*2]
    sbc r2, r1
    st  [x+limbs*2], r2
    addx 1
    cmpx limbs
    jnz neg_loop
    jmp emit

mul_or_div:
    cmpi r1, 0
    jnz div_

mul_:                           ; P = A * B, one multiplier bit at a time
    ldy limbs*bits
mul_next_bit:
    ldx 0                       ; P = P * 2
    cmp r0, r0
mul_shift_p:
    ld  r1, [x+limbs*2]
    adc r1, r1
    st  [x+limbs*2], r1
    addx 1
    cmpx limbs*2
    jnz mul_shift_p
    ldx 0                       ; B = B * 2, top bit falls into the carry
    cmp r0, r0
mul_shift_b:
    ld  r1, [x+limbs]
    adc r1, r1
    st  [x+limbs], r1
    addx 1
    cmpx limbs
    jnz mul_shift_b
    jnc mul_done_bit            ; that multiplier bit was 0
    ldx 0                       ; P = P + A
    cmp r0, r0
mul_add_a:
    ld  r1, [x+limbs*2]
    ld  r2, [x+0]
    adc r1, r2
    st  [x+limbs*2], r1
    addx 1
    cmpx limbs
    jnz mul_add_a
mul_carry:                      ; push the carry through the upper chunks
    ld  r1, [x+limbs*2]
    adc r1, r0
    st  [x+limbs*2], r1
    addx 1
    cmpx limbs*2
    jnz mul_carry
mul_done_bit:
    djnz mul_next_bit
    jmp emit

div_:                           ; long division: P = (remainder : quotient)
    ldx 0
    ldi r2, 0
div_check:                      ; is B zero?
    ld  r1, [x+limbs]
    or  r2, r1
    addx 1
    cmpx limbs
    jnz div_check
    cmpi r2, 0
    jnz div_copy_a
    ldi r5, 1
    jmp emit
div_copy_a:                     ; quotient register starts as the dividend
    ldx 0
div_copy_loop:
    ld  r1, [x+0]
    st  [x+limbs*2], r1
    addx 1
    cmpx limbs
    jnz div_copy_loop
    ldy limbs*bits
div_next_bit:                   ; shift (remainder : quotient) left by one bit
    ldx 0
    cmp r0, r0
div_shift:
    ld  r1, [x+limbs*2]
    adc r1, r1
    st  [x+limbs*2], r1
    addx 1
    cmpx limbs*2
    jnz div_shift
    ldi r1, 0
    adc r1, r0                  ; bit shifted out of the remainder
    st  [x+limbs*2], r1         ; keep it in the spare word
    ldx 0                       ; try remainder = remainder - B
    cmp r0, r0
div_sub:
    ld  r1, [x+limbs*3]
    ld  r2, [x+limbs]
    sbc r1, r2
    st  [x+limbs*3], r1
    addx 1
    cmpx limbs
    jnz div_sub
    jnc div_keep                ; it fit
    ld  r1, [x+limbs*3]         ; borrowed, but fine if a bit overflowed out
    cmpi r1, 0
    jnz div_keep
    ldx 0                       ; didn't fit: put B back
    cmp r0, r0
div_restore:
    ld  r1, [x+limbs*3]
    ld  r2, [x+limbs]
    adc r1, r2
    st  [x+limbs*3], r1
    addx 1
    cmpx limbs
    jnz div_restore
    jmp div_done_bit
div_keep:                       ; it fit: this quotient bit is 1
    ldx 0
    ld  r1, [x+limbs*2]
    addi r1, 1
    st  [x+limbs*2], r1
div_done_bit:
    djnz div_next_bit

emit:                           ; send the flag, then every result chunk
    out r5
    ldx 0
emit_loop:
    ld  r1, [x+limbs*2]
    out r1
    addx 1
    cmpx limbs*2
    jnz emit_loop
    hlt
