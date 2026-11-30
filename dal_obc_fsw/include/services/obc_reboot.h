#ifndef DAL_OBC_REBOOT_H
#define DAL_OBC_REBOOT_H

/* Returns 0 when scheduled (also for an already pending request), -1 on error.
 * An accepted request is not proof that Linux has rebooted. */
int obc_reboot_request(void);
void obc_reboot_stop(void);

#endif
