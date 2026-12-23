.bits 1
.ram 8K
; Text in and out works even on a 1-bit CPU, because characters and pointers
; live in the 16-bit a registers.
    mov  a0, #ask
    bl   print
    mov  a1, #name
read:
    getc a2
    blo  greet              ; C = 0: end of input
    cmp  a2, #'\n'
    beq  greet
    str  a2, [a1]
    add  a1, a1, #1
    cmp  a1, #name+31
    blo  read
greet:
    mov  a2, #0
    str  a2, [a1]           ; end the string
    mov  a0, #hello
    bl   print
    mov  a0, #name
    bl   print
    putc #'!'
    putc #'\n'
    hlt

; print the zero-terminated string at a0 (changes a0 and a5)
print:
    ldr  a5, [a0]
    cbz  a5, printed
    putc a5
    add  a0, a0, #1
    b    print
printed:
    ret

.data
ask:    .asciz "What is your name? "
hello:  .asciz "Hello, "
name:   .space 32