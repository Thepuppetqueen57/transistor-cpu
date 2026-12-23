.bits 4
.ram 8K
; Prints Fibonacci numbers until the next one would not fit in .bits bits.
; Change .bits to 32 or 128 to see it go further.
    mov  r1, #0             ; previous
    mov  r2, #1             ; current
loop:
    putn r1
    adds r3, r1, r2         ; next = previous + current
    bhs  done               ; carry set: it overflowed
    mov  r1, r2
    mov  r2, r3
    b    loop
done:
    putn r2
    hlt