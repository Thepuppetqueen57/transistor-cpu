; Prints Fibonacci numbers until the next one would not fit in the CPU's width.
    ldi r1, 0           ; previous
    ldi r2, 1           ; current
loop:
    out r1
    mov r3, r1
    add r3, r2          ; next = previous + current
    jc  done            ; carry means it overflowed
    mov r1, r2
    mov r2, r3
    jmp loop
done:
    out r2
    hlt
