.bits 6
.ram 8K
; Stores the first six squares in data memory, then adds them up. Prints 55.
    mov  a0, #table
    mov  r2, #0             ; i*i
    mov  r3, #1             ; 2i+1
    mov  a1, #6
fill:
    str  r2, [a0]
    add  r2, r2, r3         ; (i+1)^2 = i^2 + 2i + 1
    add  r3, r3, #2
    add  a0, a0, #1
    sub  a1, a1, #1
    cbnz a1, fill

    mov  r4, #0             ; total
    mov  a1, #0             ; index
sum:
    mov  a0, #table
    ldr  r2, [a0, a1]
    add  r4, r4, r2
    add  a1, a1, #1
    cmp  a1, #6
    blt  sum
    putn r4
    hlt

.data
table: .space 6