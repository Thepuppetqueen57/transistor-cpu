.bits 8
.ram 8K
; Prints every prime up to number input 0 (trial division):  --in 30
    in   r5, #0             ; limit
    mov  r1, #1             ; n
next_n:
    cmp  r1, r5
    bhs  finish
    add  r1, r1, #1
    mov  r2, #2             ; divisor
try:
    cmp  r2, r1
    beq  prime              ; reached n: no divisor found
    mov  r3, r1             ; remainder = n
modulo:
    cmp  r3, r2
    blo  mod_done
    sub  r3, r3, r2
    b    modulo
mod_done:
    cbz  r3, next_n         ; divides evenly: not prime
    add  r2, r2, #1
    b    try
prime:
    putn r1
    b    next_n
finish:
    hlt