; Greatest common divisor of input ports 0 and 1 (Euclid, by subtraction).
    in  r1, 0
    in  r2, 1
    cmpi r1, 0
    jz  a_zero
    cmpi r2, 0
    jz  b_zero
loop:
    cmp r1, r2
    jz  done
    jc  smaller         ; r1 < r2
    sub r1, r2
    jmp loop
smaller:
    sub r2, r1
    jmp loop
done:
    out r1
    hlt
a_zero:
    out r2
    hlt
b_zero:
    out r1
    hlt
