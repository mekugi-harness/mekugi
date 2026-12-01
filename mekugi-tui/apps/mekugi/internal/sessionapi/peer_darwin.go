package sessionapi

import (
	"net"

	"golang.org/x/sys/unix"
)

// peer reports the user at the other end of a Unix socket connection,
// as the kernel recorded it.
func peer(conn net.Conn) (uid int, err error) {
	uid, _, err = peerCreds(conn)
	return uid, err
}

func peerCreds(conn net.Conn) (uid, pid int, err error) {
	err = control(conn, func(fd int) error {
		cred, err := unix.GetsockoptXucred(fd, unix.SOL_LOCAL, unix.LOCAL_PEERCRED)
		if err != nil {
			return err
		}
		peerPID, err := unix.GetsockoptInt(fd, unix.SOL_LOCAL, unix.LOCAL_PEERPID)
		if err != nil {
			return err
		}
		uid = int(cred.Uid)
		pid = peerPID
		return nil
	})
	return uid, pid, err
}
