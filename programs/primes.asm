; Prints every prime up to the number on input port 0 (trial division).
; Needs a width big enough to hold the limit. Try --in 30 at 8 bits.
    in  r5, 0           ; limit
    ldi r1, 1           ; n
next_n:
    cmp r1, r5
    jnc finish          ; n >= limit: done
    inc r1
    ldi r2, 2           ; divisor
try:
    cmp r2, r1
    jz  prime           ; reached n itself: no divisor found
    mov r3, r1          ; remainder = n
mod:
    cmp r3, r2
    jc  mod_done        ; remainder < divisor
    sub r3, r2
    jmp mod
mod_done:
    tst r3
    jz  next_n          ; divides evenly: not prime
    inc r2
    jmp try
prime:
    out r1
    jmp next_n
finish:
    hlt
