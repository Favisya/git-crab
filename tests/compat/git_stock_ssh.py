"""A disposable GitLab Shell SSH listener using only the reference Workhorse socket."""

from contextlib import contextmanager
import json
import select
import shlex
import subprocess
from uuid import uuid4

RUBY = '/opt/gitlab/embedded/bin/ruby'
START = r'''
require 'fileutils'
require 'json'
require 'socket'
require 'yaml'
root = ARGV.fetch(0)
Dir.mkdir(root, 0700)
server = nil
begin
  File.write(File.join(root, 'supervisor.pid'), Process.pid)
  key = File.join(root, 'host.key')
  File.open(key, 'wb', 0600) { |file| IO.copy_stream(STDIN, file) }
  socket = TCPServer.new('127.0.0.1', 0)
  port = socket.addr[1]
  socket.close
  config = YAML.safe_load_file('/var/opt/gitlab/gitlab-shell/config.yml')
  abort 'unexpected reference GitLab Shell configuration' unless
    config['user'] == 'git' && config['gitlab_url'].start_with?('http+unix://')
  log = File.join(root, 'shell.log')
  config['log_file'] = log
  config['sshd'] = {
    'listen' => "127.0.0.1:#{port}", 'web_listen' => '127.0.0.1:0',
    'host_key_files' => [key], 'grace_period' => 1
  }
  File.write(File.join(root, 'config.yml'), YAML.dump(config), mode: 'w', perm: 0600)
  server = Process.spawn('/opt/gitlab/embedded/service/gitlab-shell/bin/gitlab-sshd',
                         '-config-dir', root, out: log, err: log)
  Signal.trap('TERM') { Process.kill('TERM', server) }
  ready = false
  100.times do
    begin
      TCPSocket.open('127.0.0.1', port, &:close)
      ready = true
      break
    rescue Errno::ECONNREFUSED
      sleep 0.05
    end
  end
  abort 'fixture SSH listener failed to start' unless ready
  puts JSON.generate(port: port)
  STDOUT.flush
  Process.wait(server)
ensure
  if server
    begin
      if Process.waitpid(server, Process::WNOHANG).nil?
        Process.kill('TERM', server)
        Process.wait(server)
      end
    rescue Errno::ECHILD, Errno::ESRCH
      # Already stopped.
    end
  end
  FileUtils.remove_entry(root)
end
'''
STOP = r'''
root = ARGV.fetch(0)
path = File.join(root, 'supervisor.pid')
exit unless File.file?(path)
pid = Integer(File.read(path))
cmdline = File.binread("/proc/#{pid}/cmdline").split("\0")
abort 'unexpected fixture supervisor' unless cmdline.include?(root)
Process.kill('TERM', pid)
'''
STREAM = r'''
socket = TCPSocket.new('127.0.0.1', Integer(ARGV.fetch(0)))
copy = Thread.new do
  begin
    IO.copy_stream(STDIN, socket)
  rescue Errno::EPIPE, Errno::ECONNRESET
  ensure
    socket.close_write rescue nil
  end
end
IO.copy_stream(socket, STDOUT)
copy.kill
'''


@contextmanager
def stock_proxy(container, host_key):
    remote = '/tmp/forge-17-sshd-' + uuid4().hex
    command = ['docker', 'exec', '--user', 'git']
    with host_key.open('rb') as key, subprocess.Popen(
        [*command, '-i', container, RUBY, '-e', START, remote], stdin=key, stdout=subprocess.PIPE,
    ) as process:
        try:
            ready, _, _ = select.select([process.stdout], [], [], 15)
            line = process.stdout.readline() if ready else b''
            assert line, 'isolated GitLab Shell did not start'
            port = int(json.loads(line)['port'])
            yield shlex.join([*command, '-i', container, RUBY, '-rsocket', '-e', STREAM, str(port)])
        finally:
            if process.poll() is None:
                subprocess.run([*command, container, RUBY, '-e', STOP, remote],
                               timeout=10, check=True, stdout=subprocess.DEVNULL)
            process.wait(timeout=15)
            subprocess.run([*command, container, 'test', '!', '-e', remote], timeout=10, check=True)
